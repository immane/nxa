use super::*;

pub(super) fn usage() -> ! {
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
pub(super) fn parse_args(argv: &[String]) -> CliAction {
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
