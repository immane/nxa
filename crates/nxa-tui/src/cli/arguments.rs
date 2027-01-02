use super::*;

/// Parses the supported project, permission, and help flags.
/// Unknown flags and bare words are usage errors.
pub(super) fn parse_startup_args_for(argv: &[String], entry: EntryPoint) -> StartupAction {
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
pub(super) fn parse_startup_args(argv: &[String]) -> StartupAction {
    parse_startup_args_for(argv, EntryPoint::Standalone)
}
/// Prints actionable help or a concise invalid-argument diagnostic.
/// Keeping the exit separate from parsing makes rejection paths testable.
pub(super) fn startup_usage(help: bool, entry: EntryPoint) -> ! {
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
pub(super) fn validate_execution_args(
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
