//! `nxa-server` binary: loopback HTTP frontend for the agent runtime.
//!
//! Binds `127.0.0.1` only. Real tools/providers require bearer authentication;
//! inference requires an explicit provider selection.
//! Do not expose this server to a network.

#![forbid(unsafe_code)]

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
fn server_runtime_limits() -> nxa_core::Limits {
    nxa_config::SettingsProfile::Server.default_limits()
}
#[cfg(test)]
const BENCHMARK_RETAINED_CONTEXT_ITEMS: usize = 8_192;
/// Maximum simultaneously serviced sockets; excess connections are closed
/// immediately instead of creating another unbounded thread.
const MAX_CONNECTIONS: usize = 64;

fn usage() -> ! {
    eprintln!(
        "usage: nxa-server [--port N] [--config PATH] [--base-config PATH] [--config-overlay PATH ...] [--check-config|--print-effective-config] [--session-store DIRECTORY] [--tools none|real] [--tools-root PATH] [--strict-tools] [--permission-mode strict|development|unrestricted] [--network enabled|disabled] [--execution local|container] [--gateway-image IMAGE@sha256:DIGEST] [--container-image IMAGE@sha256:DIGEST] [--benchmark-pilot] [--auth-token-env NAME] [--help]"
    );
    eprintln!("  Serves the loopback API on 127.0.0.1:N (default {DEFAULT_PORT}).");
    eprintln!("  --config overrides NXA_CONFIG and the platform config path.");
    eprintln!(
        "  --base-config and repeatable --config-overlay select operational settings layers; NXA_BASE_CONFIG overrides the machine base."
    );
    eprintln!(
        "  --check-config validates all selected config; --print-effective-config prints resolved operational settings."
    );
    #[cfg(unix)]
    eprintln!(
        "  --peer-runtime JSON must be first; dedicated trusted peer bindings require an authenticated local server."
    );
    #[cfg(unix)]
    eprintln!(
        "  --session-store opts into private revision-6 session history in a dedicated directory."
    );
    eprintln!("  --benchmark-pilot enables isolated benchmark execution requirements.");
    eprintln!(
        "  --auth-token-env reads a 64-hex-character bearer token from the named environment variable. Required for inference, including Free."
    );
    #[cfg(unix)]
    eprintln!(
        "  --tools real executes filesystem tools and sandboxed host_exec with --tools-root as the project (local default: ~/nxa-workspace);"
    );
    #[cfg(unix)]
    eprintln!(
        "  real tools default to development mode; --strict-tools requires approval for writes/exec; --permission-mode selects strict, development, or explicit unrestricted local execution. The default --tools none disables workspace tools."
    );
    #[cfg(not(unix))]
    eprintln!(
        "  Windows: --tools real --strict-tools enables project-local read/list only. Only strict --permission-mode is available; Development, container, and --session-store are unavailable."
    );
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    eprintln!(
        "  --history-default opts into private revision-6 history for the verified --tools-root checkout; it requires --tools real --strict-tools."
    );
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    eprintln!(
        "  --windows-beta explicitly adds approval-gated MXC commands to a strict startup project. NTFS hard-link isolation is not guaranteed."
    );
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    eprintln!(
        "  --initialize-windows-config FILE --tools-root PATH saves the first private provider/model document without replacing existing configuration."
    );
    #[cfg(feature = "container")]
    eprintln!(
        "  container mode requires --tools real and both immutable image references; --tools-root defaults to the current directory. Isolation is unvalidated."
    );
    #[cfg(not(feature = "container"))]
    eprintln!("  container mode requires a build with --features container.");
    std::process::exit(2);
}

#[cfg(unix)]
fn desktop_project(path: &std::path::Path) -> Option<PathBuf> {
    if !path.is_absolute() || !path.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    crate::projects::validate_project_root(path).ok()
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn desktop_credential() -> String {
    use std::io::Read;

    let mut credential = [0; 64];
    if std::io::stdin().lock().read_exact(&mut credential).is_err()
        || !credential.iter().all(u8::is_ascii_hexdigit)
    {
        eprintln!("nxa-server: Windows desktop handoff credential is missing or invalid");
        std::process::exit(1);
    }
    String::from_utf8(credential.to_vec()).expect("verified ASCII")
}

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

fn parse_args(argv: &[String]) -> CliAction {
    let mut network_access = None;
    let mut windows_beta = false;
    let mut port = None;
    let mut config: Option<String> = None;
    let mut tools = None;
    let mut tools_root: Option<String> = None;
    let mut strict_tools = false;
    let mut permission_mode = None;
    let mut execution = None;
    let mut gateway_image = None;
    let mut workload_image = None;
    let mut auth_token_env = None;
    let mut benchmark_pilot = false;
    let mut session_store = None;
    let mut history_default = false;
    let mut base_config = None;
    let mut config_overlays = Vec::new();
    let mut check_config = false;
    let mut print_effective_config = false;
    let mut args = argv.iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return CliAction::Usage,
            "--strict-tools" => strict_tools = true,
            "--permission-mode" => {
                if permission_mode.is_some() {
                    return CliAction::Usage;
                }
                permission_mode = match args
                    .next()
                    .and_then(|value| nxa_config::PermissionMode::parse(value.as_str()))
                {
                    Some(mode) => Some(mode),
                    None => return CliAction::Usage,
                };
            }
            "--windows-beta" => {
                if windows_beta
                    || !cfg!(all(
                        target_os = "windows",
                        target_arch = "x86_64",
                        target_env = "msvc",
                        feature = "windows-beta"
                    ))
                {
                    return CliAction::Usage;
                }
                windows_beta = true;
            }
            "--network" => {
                if network_access.is_some() {
                    return CliAction::Usage;
                }
                let Some(enabled) = args
                    .next()
                    .and_then(|value| nxa_config::parse_tool_network(value))
                else {
                    return CliAction::Usage;
                };
                network_access = Some(enabled);
            }
            "--session-store" => {
                if session_store.is_some() {
                    return CliAction::Usage;
                }
                session_store = match args.next() {
                    Some(value) if !value.is_empty() && !value.starts_with("--") => {
                        Some(value.clone())
                    }
                    _ => return CliAction::Usage,
                };
            }
            "--history-default" => {
                if !cfg!(all(
                    target_os = "windows",
                    target_arch = "x86_64",
                    target_env = "msvc"
                )) || history_default
                {
                    return CliAction::Usage;
                }
                history_default = true;
            }
            "--benchmark-pilot" => {
                if benchmark_pilot {
                    return CliAction::Usage;
                }
                benchmark_pilot = true;
            }
            "--execution" => {
                if execution.is_some() {
                    return CliAction::Usage;
                }
                execution = match args.next().map(String::as_str) {
                    Some("local") => Some(ExecutionMode::Local),
                    Some("container") => Some(ExecutionMode::Container),
                    _ => return CliAction::Usage,
                };
            }
            "--gateway-image" => {
                if gateway_image.is_some() {
                    return CliAction::Usage;
                }
                gateway_image = match args.next() {
                    Some(value) if !value.is_empty() => Some(value.clone()),
                    _ => return CliAction::Usage,
                };
            }
            "--container-image" => {
                if workload_image.is_some() {
                    return CliAction::Usage;
                }
                workload_image = match args.next() {
                    Some(value) if !value.is_empty() => Some(value.clone()),
                    _ => return CliAction::Usage,
                };
            }
            "--auth-token-env" => match args.next() {
                Some(value) if !value.is_empty() => auth_token_env = Some(value.clone()),
                _ => return CliAction::Usage,
            },
            "--port" => match args.next().and_then(|value| value.parse().ok()) {
                Some(value) => port = Some(value),
                None => return CliAction::Usage,
            },
            // An explicit empty value is accepted as a path the resolver
            // then rejects, rather than being silently dropped here: one
            // layer owns path precedence.
            "--config" => match args.next() {
                Some(value) => config = Some(value.clone()),
                None => return CliAction::Usage,
            },
            "--base-config" => {
                if base_config.is_some() {
                    return CliAction::Usage;
                }
                base_config = match args.next() {
                    Some(value) if !value.is_empty() && !value.starts_with("--") => {
                        Some(PathBuf::from(value))
                    }
                    _ => return CliAction::Usage,
                };
            }
            "--config-overlay" => match args.next() {
                Some(value) if !value.is_empty() && !value.starts_with("--") => {
                    config_overlays.push(PathBuf::from(value));
                }
                _ => return CliAction::Usage,
            },
            "--check-config" => check_config = true,
            "--print-effective-config" => print_effective_config = true,
            "--tools" => match args.next().map(String::as_str) {
                Some("real") => tools = Some(nxa_config::ServerToolsMode::Real),
                Some("none") => tools = Some(nxa_config::ServerToolsMode::Disabled),
                Some("fake" | "fakes") => return CliAction::ObsoleteToolsMode,
                _ => return CliAction::Usage,
            },
            "--tools-root" => match args.next() {
                Some(value) => tools_root = Some(value.clone()),
                None => return CliAction::Usage,
            },
            _ => return CliAction::Usage,
        }
    }
    if history_default && session_store.is_some() {
        return CliAction::Usage;
    }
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
    }
}

fn print_config_check(launch: &ResolvedLaunch, check_config: bool, print_effective_config: bool) {
    if check_config {
        println!("Configuration is valid.");
        std::process::exit(0);
    }
    if print_effective_config {
        let backend = if !launch.tools_real {
            "none"
        } else if launch.execution == ExecutionMode::Container {
            "container"
        } else {
            "local"
        };
        let mode = (backend == "local").then(|| {
            launch
                .settings
                .permission_mode()
                .unwrap_or(if launch.strict_tools {
                    nxa_config::PermissionMode::Strict
                } else {
                    nxa_config::PermissionMode::Development
                })
        });
        println!(
            "{}",
            nxa_config::settings_json_with_execution(&launch.settings, backend, mode)
        );
        std::process::exit(0);
    }
}

fn bootstrap_failure(error: BootstrapError) -> ! {
    let code = match error {
        BootstrapError::Configuration { error, path } => {
            eprintln!("nxa-server: {error} ({})", path.display());
            1
        }
        BootstrapError::InvalidOperationalSettings { error, notices } => {
            for notice in notices {
                eprintln!("nxa-server: {notice}");
            }
            eprintln!("nxa-server: invalid operational settings ({error})");
            2
        }
        BootstrapError::WindowsBetaRequiresStrictStartupProject => {
            eprintln!(
                "nxa-server: Windows Beta requires --tools real --strict-tools and an explicit startup project"
            );
            2
        }
        BootstrapError::WindowsProviderConfigurationNeedsStartupProject => {
            eprintln!("nxa-server: Windows provider configuration needs a valid startup project");
            2
        }
        BootstrapError::WindowsStartupProjectCannotBeBound => {
            eprintln!(
                "nxa-server: startup project cannot be bound for Windows provider configuration"
            );
            2
        }
        BootstrapError::WindowsConfigurationStore { error }
        | BootstrapError::WindowsProviderDocument { error } => {
            eprintln!("nxa-server: {error}");
            1
        }
        BootstrapError::WindowsProviderDocumentNotFound => {
            eprintln!("nxa-server: explicit Windows provider document was not found");
            1
        }
        BootstrapError::WindowsProviderConfigurationRequiresEnvironmentCredentials => {
            eprintln!(
                "nxa-server: Windows provider configuration requires environment credential references"
            );
            2
        }
        BootstrapError::InvalidLaunchSelection => usage(),
        BootstrapError::PermissionMode(reason) => {
            eprintln!("nxa-server: {reason}");
            2
        }
        BootstrapError::WindowsRealToolsRequireStrict => {
            eprintln!(
                "nxa-server: Windows real tools require --tools real --strict-tools (read/list only)"
            );
            2
        }
        BootstrapError::WindowsSessionStorePathUnsupported => {
            eprintln!("nxa-server: --session-store is unavailable in the Windows native server");
            2
        }
        BootstrapError::ProjectCatalog { error, path } => {
            eprintln!("nxa-server: {error} ({})", path.display());
            1
        }
        BootstrapError::ContainerFeatureDisabled => {
            eprintln!(
                "nxa-server: container execution is not enabled; rebuild with --features container"
            );
            2
        }
        BootstrapError::ContainerImageDigest => {
            eprintln!("nxa-server: container images must use immutable sha256 digests");
            2
        }
        BootstrapError::SessionStoreUnavailable { detail } => {
            eprintln!("nxa-server: cannot open session store ({detail})");
            1
        }
        BootstrapError::DirectorySessionStoreUnavailable { detail } => {
            eprintln!("nxa-server: cannot open directory session store ({detail})");
            1
        }
    };
    std::process::exit(code);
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
mod cov_main_args {
    //! Coverage for the binary's private argv parser, which no external
    //! caller can reach and which the integration suite never invokes.
    //!
    //! `parse_args` returns instead of exiting, so every branch is
    //! assertable here, including all five rejection paths that `main`
    //! turns into the usage banner plus exit 2.
    //!
    //! Every assertion uses fixed literals with no clock, randomness,
    //! environment, or network access, so the suite is deterministic and
    //! leaves no listening socket behind.

    use super::{
        BENCHMARK_MAX_MODEL_TURNS, BENCHMARK_MAX_TOOL_CALLS, BENCHMARK_MAX_TOOL_CALLS_PER_TURN,
        BENCHMARK_RETAINED_CONTEXT_ITEMS, CliAction, DEFAULT_PORT, ExecutionMode, parse_args,
    };
    use nxa_core::Limits;

    #[test]
    fn tool_network_flag_defaults_and_validation() {
        let argv = |args: &[&str]| {
            std::iter::once("nxa-server")
                .chain(args.iter().copied())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        for (flags, expected) in [
            (vec![], None),
            (vec!["--network", "enabled"], Some(true)),
            (vec!["--network", "disabled", "--strict-tools"], Some(false)),
        ] {
            let CliAction::Run { network_access, .. } = parse_args(&argv(&flags)) else {
                panic!("valid network flag");
            };
            assert_eq!(network_access, expected);
        }
        for flags in [
            vec!["--network"],
            vec!["--network", "false"],
            vec!["--network", "enabled", "--network", "disabled"],
        ] {
            assert!(matches!(parse_args(&argv(&flags)), CliAction::Usage));
        }
    }

    #[test]
    fn windows_beta_flag_is_not_a_default_or_a_non_windows_mode() {
        assert!(matches!(
            parse_args(&argv(&[])),
            CliAction::Run {
                windows_beta: false,
                ..
            }
        ));
        assert_eq!(
            matches!(
                parse_args(&argv(&["--windows-beta"])),
                CliAction::Run {
                    windows_beta: true,
                    ..
                }
            ),
            cfg!(all(
                target_os = "windows",
                target_arch = "x86_64",
                target_env = "msvc",
                feature = "windows-beta"
            ))
        );
        assert!(matches!(
            parse_args(&argv(&["--windows-beta", "--windows-beta"])),
            CliAction::Usage
        ));
    }

    #[test]
    fn connection_admission_stops_at_the_hard_cap_and_reopens_on_release() {
        let active = std::sync::atomic::AtomicUsize::new(super::MAX_CONNECTIONS - 1);
        assert!(super::try_acquire_connection(
            &active,
            super::MAX_CONNECTIONS
        ));
        assert_eq!(
            active.load(std::sync::atomic::Ordering::Acquire),
            super::MAX_CONNECTIONS
        );
        assert!(!super::try_acquire_connection(
            &active,
            super::MAX_CONNECTIONS
        ));
        active.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        assert!(super::try_acquire_connection(
            &active,
            super::MAX_CONNECTIONS
        ));
    }

    #[test]
    fn configured_connection_admission_reduces_but_never_raises_the_hard_cap() {
        let settings = nxa_config::ServerSettings {
            max_connections: 2,
            ..Default::default()
        };
        let active = std::sync::atomic::AtomicUsize::new(0);
        assert!(super::try_acquire_connection(
            &active,
            settings.max_connections
        ));
        assert!(super::try_acquire_connection(
            &active,
            settings.max_connections
        ));
        assert!(!super::try_acquire_connection(
            &active,
            settings.max_connections
        ));
        active.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        assert!(super::try_acquire_connection(
            &active,
            settings.max_connections
        ));
        active.store(super::MAX_CONNECTIONS, std::sync::atomic::Ordering::Release);
        assert!(!super::try_acquire_connection(&active, usize::MAX));
    }

    /// Builds the full argv vector a process would receive. `parse_args`
    /// skips element 0 as the program path, so every case must supply that
    /// leading entry; a missing one would shift the first flag out of view.
    fn argv(args: &[&str]) -> Vec<String> {
        std::iter::once("nxa-server")
            .chain(args.iter().copied())
            .map(str::to_string)
            .collect()
    }

    /// Unwraps the `Run` variant, asserting the branch was taken.
    fn run(
        args: &[&str],
    ) -> (
        Option<u16>,
        Option<String>,
        Option<nxa_config::ServerToolsMode>,
        Option<String>,
    ) {
        match parse_args(&argv(args)) {
            CliAction::Run {
                port,
                config,
                tools,
                tools_root,
                ..
            } => (port, config, tools, tools_root),
            CliAction::ObsoleteToolsMode | CliAction::Usage => {
                panic!("expected a run action for {args:?}")
            }
        }
    }

    /// The port half of a `Run` variant, for the port-only cases.
    fn port(args: &[&str]) -> u16 {
        run(args).0.unwrap_or(DEFAULT_PORT)
    }

    /// The explicit `--config` value of a `Run` variant.
    fn config(args: &[&str]) -> Option<String> {
        run(args).1
    }

    /// The tool wiring of a `Run` variant: real reads plus optional root.
    fn tools(args: &[&str]) -> (bool, Option<String>) {
        let parsed = run(args);
        (
            parsed.2 == Some(nxa_config::ServerToolsMode::Real),
            parsed.3,
        )
    }

    /// Asserts the parser rejects the flags with usage.
    fn usage(args: &[&str]) {
        assert!(
            matches!(parse_args(&argv(args)), CliAction::Usage),
            "expected usage for {args:?}"
        );
    }

    /// With no flags at all the parser must fall back to the documented
    /// default loopback port rather than guessing or rejecting the empty
    /// command line. An empty argv is included because it exercises the same
    /// "loop body never runs" path as a bare program name.
    #[test]
    fn no_arguments_selects_the_documented_default_port() {
        assert_eq!(port(&[]), DEFAULT_PORT);
        assert_eq!(port(&[]), DEFAULT_PORT);
        // Pin the advertised default so a constant change is a deliberate,
        // reviewable edit rather than a silent contract drift.
        assert_eq!(DEFAULT_PORT, 8471);
    }

    #[test]
    fn real_tools_default_to_development_and_strict_is_explicit() {
        assert!(matches!(
            parse_args(&argv(&["--tools", "real"])),
            CliAction::Run {
                tools: Some(nxa_config::ServerToolsMode::Real),
                strict_tools: false,
                ..
            }
        ));
        assert!(matches!(
            parse_args(&argv(&["--tools", "real", "--strict-tools"])),
            CliAction::Run {
                tools: Some(nxa_config::ServerToolsMode::Real),
                strict_tools: true,
                ..
            }
        ));
    }

    #[test]
    fn container_mode_requires_real_tools_and_digest_images_and_defaults_workspace() {
        let args = [
            "--tools",
            "real",
            "--execution",
            "container",
            "--gateway-image",
            "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--container-image",
            "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ];
        assert!(matches!(
            parse_args(&argv(&args)),
            CliAction::Run {
                execution: Some(ExecutionMode::Container),
                tools: Some(nxa_config::ServerToolsMode::Real),
                tools_root: None,
                ..
            }
        ));
        assert!(matches!(
            parse_args(&argv(&["--execution", "container"])),
            CliAction::Run { .. }
        ));
    }

    #[test]
    fn benchmark_pilot_is_explicit_and_requires_container_tools() {
        assert!(matches!(
            parse_args(&argv(&["--benchmark-pilot"])),
            CliAction::Run { .. }
        ));
        let args = [
            "--tools",
            "real",
            "--execution",
            "container",
            "--gateway-image",
            "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--container-image",
            "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "--benchmark-pilot",
        ];
        assert!(matches!(
            parse_args(&argv(&args)),
            CliAction::Run {
                benchmark_pilot: true,
                execution: Some(ExecutionMode::Container),
                ..
            }
        ));
        usage(&["--benchmark-pilot", "--benchmark-pilot"]);
    }

    #[test]
    fn benchmark_pilot_budget_is_large_but_finite_and_validated() {
        let mut limits = Limits::m0_test();
        limits.max_model_turns_per_run = BENCHMARK_MAX_MODEL_TURNS;
        limits.max_tool_calls_per_run = BENCHMARK_MAX_TOOL_CALLS;
        limits.max_tool_calls_per_turn = BENCHMARK_MAX_TOOL_CALLS_PER_TURN;
        limits.run_duration = Limits::M0_TEST_MAX_DURATION;
        limits.per_tool_timeout = super::BENCHMARK_TOOL_TIMEOUT;
        limits.retained_context_items = BENCHMARK_RETAINED_CONTEXT_ITEMS;
        assert_eq!(limits.max_model_turns_per_run, 500);
        assert_eq!(limits.max_tool_calls_per_run, 4_096);
        assert_eq!(
            limits.per_tool_timeout,
            std::time::Duration::from_secs(3_600)
        );
        assert_eq!(
            limits.run_duration,
            std::time::Duration::from_secs(24 * 60 * 60)
        );
        assert!(limits.validate().is_ok());
    }

    #[test]
    fn ordinary_server_uses_benchmark_runtime_limits() {
        let limits = super::server_runtime_limits();
        assert_eq!(
            limits.per_tool_timeout,
            std::time::Duration::from_secs(3_600)
        );
        assert_eq!(limits.run_duration, std::time::Duration::from_secs(86_400));
        assert!(limits.validate().is_ok());
    }

    #[test]
    fn auth_token_source_is_an_environment_variable_name_only() {
        assert!(matches!(
            parse_args(&argv(&["--auth-token-env", "NXA_SERVER_TOKEN"])),
            CliAction::Run {
                auth_token_env: Some(name),
                ..
            } if name == "NXA_SERVER_TOKEN"
        ));
        usage(&["--auth-token-env"]);
        usage(&["--auth-token-env", ""]);
    }

    #[test]
    fn session_store_is_explicit_and_preserves_the_directory() {
        assert!(matches!(
            parse_args(&argv(&[])),
            CliAction::Run {
                session_store: None,
                ..
            }
        ));
        assert!(matches!(
            parse_args(&argv(&["--session-store", "run/private session-store", "--port", "9401"])),
            CliAction::Run { session_store: Some(directory), port: Some(9401), .. }
                if directory == "run/private session-store"
        ));
        usage(&["--session-store"]);
        usage(&["--session-store", ""]);
        usage(&["--session-store", "--port", "9401"]);
        usage(&["--session-store", "first", "--session-store", "second"]);
    }

    /// `--port N` is the only way to move the listener off the default, so a
    /// valid value must be reported unchanged.
    #[test]
    fn port_flag_selects_the_requested_port() {
        assert_eq!(port(&["--port", "9401"]), 9401);
    }

    /// The value is parsed as a plain decimal `u16`: both ends of the range
    /// are accepted by the parser, and leading zeros are not read as an
    /// octal literal. Port 0 is a bind failure that belongs to `main`, not a
    /// rejection here.
    #[test]
    fn port_flag_accepts_the_whole_u16_range_in_decimal() {
        assert_eq!(port(&["--port", "0"]), 0);
        assert_eq!(port(&["--port", "65535"]), u16::MAX);
        assert_eq!(port(&["--port", "00080"]), 80);
    }

    /// Passing the default explicitly must be indistinguishable from omitting
    /// the flag, which keeps the two spellings of the same configuration
    /// equivalent.
    #[test]
    fn explicit_default_port_matches_the_omitted_flag() {
        assert_eq!(port(&["--port", "8471"]), DEFAULT_PORT);
    }

    /// Repeating the flag is accepted by the loop and the last occurrence
    /// wins, matching how `main` treats the result as the final value rather
    /// than as a list.
    #[test]
    fn repeated_port_flag_takes_the_last_value() {
        assert_eq!(port(&["--port", "9401", "--port", "9402"]), 9402);
    }

    /// Every rejection path reports usage instead of guessing: unknown
    /// flags, a flag with no value, an unparsable port, and both help
    /// spellings. `main` turns each into the usage banner plus exit 2.
    #[test]
    fn rejection_paths_report_usage() {
        usage(&["--bogus"]);
        usage(&["--port"]);
        usage(&["--port", "not-a-port"]);
        usage(&["--port", "-1"]);
        usage(&["--config"]);
        usage(&["--help"]);
        usage(&["-h"]);
    }

    /// `--config PATH` is the only way to name a file explicitly, so a
    /// supplied value must be reported verbatim and the port must be
    /// unaffected: the two flags are independent, not positional.
    #[test]
    fn config_flag_selects_the_requested_path() {
        assert_eq!(
            config(&["--config", "/tmp/nxa-config.json"]),
            Some("/tmp/nxa-config.json".to_owned())
        );
        assert_eq!(port(&["--config", "/tmp/nxa-config.json"]), DEFAULT_PORT);
    }

    /// The parser never substitutes a default path: `None` means "no
    /// explicit path", and `resolve_path` then applies the `NXA_CONFIG`
    /// environment variable and the platform default. Parsing the value
    /// here would duplicate that precedence and let the two disagree.
    #[test]
    fn no_config_flag_leaves_path_resolution_to_the_config_layer() {
        assert_eq!(config(&[]), None);
        assert_eq!(config(&["--port", "9401"]), None);
    }

    /// Repeating the flag follows the same last-occurrence rule as
    /// `--port`, so a wrapper script can append an override.
    #[test]
    fn repeated_config_flag_takes_the_last_value() {
        assert_eq!(
            config(&[
                "--config",
                "/tmp/first.json",
                "--config",
                "/tmp/second.json"
            ]),
            Some("/tmp/second.json".to_owned())
        );
    }

    /// An empty value is preserved rather than dropped, so the resolver
    /// sees exactly what the user passed and applies its own documented
    /// empty-path rule instead of this layer inventing a default.
    #[test]
    fn empty_config_value_is_preserved_for_the_resolver() {
        assert_eq!(config(&["--config", ""]), Some(String::new()));
    }

    /// Both flags may be combined in either order; neither consumes the
    /// other's value, so the two spellings must be equivalent. Tool flags
    /// default to no workspace tools.
    #[test]
    fn port_and_config_flags_combine_independently() {
        assert_eq!(
            run(&["--port", "9401", "--config", "/tmp/c.json"]),
            (Some(9401), Some("/tmp/c.json".to_owned()), None, None)
        );
        assert_eq!(
            run(&["--config", "/tmp/c.json", "--port", "9401"]),
            (Some(9401), Some("/tmp/c.json".to_owned()), None, None)
        );
    }

    /// `--tools` selects the executor with no root by default; `none` is
    /// explicit and equivalent to omitting the flag.
    #[test]
    fn tools_flag_selects_none_by_default_and_real_on_request() {
        assert_eq!(tools(&[]), (false, None));
        assert_eq!(tools(&["--tools", "none"]), (false, None));
        assert_eq!(tools(&["--tools", "real"]), (true, None));
        assert!(matches!(
            parse_args(&argv(&["--tools", "none"])),
            CliAction::Run {
                tools: Some(nxa_config::ServerToolsMode::Disabled),
                ..
            }
        ));
    }

    #[test]
    fn legacy_fake_tools_are_rejected_with_migration_message() {
        for legacy in ["fake", "fakes"] {
            assert!(matches!(
                parse_args(&argv(&["--tools", legacy])),
                CliAction::ObsoleteToolsMode
            ));
        }
    }

    /// `--tools-root` names the jail explicitly and combines with `--tools
    /// real`; anything else is usage, never a silent default.
    #[test]
    fn tools_root_names_the_jail_explicitly() {
        assert_eq!(
            tools(&["--tools", "real", "--tools-root", "/srv/root"]),
            (true, Some("/srv/root".to_owned()))
        );
        assert_eq!(
            tools(&["--tools-root", "/srv/root", "--tools", "real"]),
            (true, Some("/srv/root".to_owned()))
        );
    }

    /// Unknown tool names and a missing root value are usage errors: the
    /// server must not guess an executor.
    #[test]
    fn unknown_tools_or_missing_roots_are_usage() {
        usage(&["--tools"]);
        usage(&["--tools", "shell"]);
        usage(&["--tools", ""]);
        usage(&["--tools-root"]);
    }

    #[test]
    fn permission_mode_flag_is_explicit_closed_case_sensitive_and_unique() {
        assert!(matches!(
            parse_args(&argv(&[])),
            CliAction::Run {
                permission_mode: None,
                ..
            }
        ));
        for (value, expected) in [
            ("strict", nxa_config::PermissionMode::Strict),
            ("development", nxa_config::PermissionMode::Development),
            ("unrestricted", nxa_config::PermissionMode::Unrestricted),
        ] {
            assert!(matches!(
                parse_args(&argv(&["--permission-mode", value])),
                CliAction::Run {
                    permission_mode: Some(mode),
                    ..
                } if mode == expected
            ));
        }
        for flags in [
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
            usage(&flags);
        }
        let CliAction::Run {
            strict_tools,
            permission_mode,
            ..
        } = parse_args(&argv(&["--strict-tools", "--permission-mode", "strict"]))
        else {
            panic!("legacy strict and explicit strict parse");
        };
        assert!(strict_tools);
        assert_eq!(permission_mode, Some(nxa_config::PermissionMode::Strict));
        assert!(matches!(
            parse_args(&argv(&[
                "--strict-tools",
                "--permission-mode",
                "development"
            ])),
            CliAction::Run {
                strict_tools: true,
                permission_mode: Some(nxa_config::PermissionMode::Development),
                ..
            }
        ));
    }
}
