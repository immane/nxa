use super::*;

pub(super) fn startup_failure(message: &'static str) -> StartupFailure {
    StartupFailure {
        message,
        detail: None,
    }
}
pub(super) fn startup_failure_exit(failure: StartupFailure) -> i32 {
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
pub(super) fn validate_container_cli_selection(options: &Options) -> Result<(), StartupFailure> {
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
pub(super) fn validate_container_selection(options: &Options) -> Result<(), StartupFailure> {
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
pub(super) fn resolve_container_images(options: &mut Options) -> Result<(), StartupFailure> {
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
pub(super) fn is_immutable_image_id(image: &str) -> bool {
    image
        .strip_prefix("sha256:")
        .is_some_and(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub(super) fn next_value(args: &[String], index: &mut usize) -> Result<String, ()> {
    let value = args.get(*index + 1).ok_or(())?.clone();
    if value.is_empty() {
        return Err(());
    }
    *index += 2;
    Ok(value)
}
pub(super) fn env_timeout(name: &str, fallback: Duration) -> Duration {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(fallback)
}
pub(super) fn load_configuration(options: &Options) -> Result<LoadedConfiguration, BootstrapError> {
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
pub(super) fn effective_execution(
    settings: &EffectiveSettings,
    cli_execution: Option<ExecutionMode>,
) -> ExecutionMode {
    cli_execution.unwrap_or(match settings.launch().execution {
        Some(ExecutionMode::Container) => ExecutionMode::Container,
        Some(ExecutionMode::Local) | None => ExecutionMode::Local,
    })
}
pub(super) fn effective_strict_tools(settings: &EffectiveSettings, cli_strict: bool) -> bool {
    match settings.permission_mode() {
        Some(PermissionMode::Strict) => true,
        Some(_) => false,
        None => cli_strict || settings.launch().strict_tools == Some(true),
    }
}
/// The effective local permission mode, or `None` when local tools are not
/// enabled. Explicit selections come from the bootstrap-resolved settings;
/// legacy startup keeps its existing strict CLI/settings behavior.
pub(super) fn effective_permission_mode(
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
pub(super) fn execution_report(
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
pub(super) fn report_permission_mode(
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
pub(super) fn canonical_tools_root_path(root: Option<&Path>) -> Option<PathBuf> {
    let root = root?;
    let canonical = std::fs::canonicalize(root).ok()?;
    canonical.is_dir().then_some(canonical)
}
#[cfg(not(unix))]
pub(super) fn canonical_tools_root(root: Option<&Path>) -> Option<String> {
    let root = root?;
    std::fs::canonicalize(root)
        .ok()?
        .to_str()
        .map(str::to_owned)
}
/// Test-only: resolves the hold hook's release marker, only with
/// `--scripted-provider`.
#[cfg(any(test, feature = "testing"))]
pub(super) fn test_hold_requests_path(scripted_provider: bool) -> Option<PathBuf> {
    if !scripted_provider {
        return None;
    }
    std::env::var_os("NXA_STDIO_TEST_HOLD_REQUESTS").map(PathBuf::from)
}
