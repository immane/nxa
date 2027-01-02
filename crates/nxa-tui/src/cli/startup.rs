use super::*;

pub(super) fn new_tui_session_id() -> io::Result<SessionId> {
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
pub(super) fn tui_runtime_limits() -> Limits {
    nxa_config::SettingsProfile::Tui.default_limits()
}
/// Test-only demo session over the shared fakes.
#[cfg(all(test, feature = "in-process"))]
pub(super) fn build_runtime() -> io::Result<(BackendSession, EventStreams)> {
    let (session, streams) = backend::demo_session(tui_runtime_limits())?;
    Ok((BackendSession::InProcess(session), streams))
}
/// Loads the user configuration for both the interactive and the headless
/// path, exactly once per process.
///
/// A missing file is not a failure: it means "not configured yet", so the
/// defaults are used silently. A file that exists but cannot be parsed or
/// validated is an explicit startup error -- silently starting with defaults
/// would hide a broken document and then overwrite it on the first terminal
/// outcome, destroying the user's actual settings.
pub(super) fn load_session_config(argv: &[String], entry: EntryPoint) -> io::Result<LoadedSession> {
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
pub(super) fn apply_tui_launch_defaults(
    args: &mut StartupArgs,
    launch: &nxa_config::LaunchSettings,
) {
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
pub(super) fn report_permission_mode(report: ExecutionReport) -> Option<PermissionMode> {
    match report {
        ExecutionReport::Strict => Some(PermissionMode::Strict),
        ExecutionReport::Development => Some(PermissionMode::Development),
        ExecutionReport::Unrestricted => Some(PermissionMode::Unrestricted),
        ExecutionReport::None | ExecutionReport::Container => None,
    }
}
pub(super) fn effective_config_json(session: &SessionConfig) -> String {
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
pub(super) fn resolve_tui_permission_mode(
    settings: &mut nxa_config::EffectiveSettings,
    args: &StartupArgs,
    real_local_tools: bool,
) -> io::Result<PermissionMode> {
    settings
        .resolve_permission_mode(args.permission_mode, args.strict_tools, real_local_tools)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))
}
pub(super) fn merge_startup_images(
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
/// Resolves the file-tool jail: an explicit `--tools-root` wins, otherwise
/// the process working directory (subdirectories included; `..` escapes are
/// still refused by the jail itself). Pure apart from reading the cwd, so
/// the precedence is unit-testable.
pub(super) fn resolve_tools_root(cli: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    cli.or_else(|| std::env::current_dir().ok())
}
/// Name of the sibling child executable.
pub(super) fn child_program_name() -> &'static str {
    if cfg!(windows) {
        "nxa-headless.exe"
    } else {
        "nxa-headless"
    }
}
/// Resolves the child from the canonical parent of `exe`, never from `PATH`.
pub(super) fn sibling_child_from_exe(exe: &Path) -> io::Result<PathBuf> {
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
pub(super) fn resolve_child_program(entry: EntryPoint) -> io::Result<PathBuf> {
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
pub(super) fn stdio_child_args(launch: &StdioLaunch) -> Vec<OsString> {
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
pub(super) fn load_tui_configuration(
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
pub(super) fn session_config_from_loaded(loaded: &LoadedConfiguration) -> SessionConfig {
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
pub(super) fn session_config_at(path: Option<std::path::PathBuf>) -> io::Result<SessionConfig> {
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
pub(super) fn session_project_dir() -> Option<String> {
    project_dir_from(std::env::current_dir())
}
/// Pure half of [`session_project_dir`]: canonicalize when possible, fall
/// back to the raw directory (a deleted cwd still displays), or `None`
/// when there is no directory or it is not representable text.
pub(super) fn project_dir_from(current: io::Result<std::path::PathBuf>) -> Option<String> {
    let dir = current.ok()?;
    std::fs::canonicalize(&dir)
        .unwrap_or(dir)
        .to_str()
        .map(str::to_owned)
}
/// Boot model: the most recently used model, else the first favourite, else
/// the first configured model, else nothing (provider-dependent work then
/// reports not-ready).
pub(super) fn boot_model(config: &UserConfig) -> Option<String> {
    config.boot_model_id().map(str::to_owned)
}
/// Rebuilds a presentation-only document from a stdio child's safe snapshot.
/// Provider routing details are deliberately absent from the wire; the
/// placeholder values below are never used to resolve a provider because
/// every run still belongs to the child. The returned document has no write
/// path, so a local write can never replace the child's file.
pub(super) fn config_from_snapshot(snapshot: &nxa_wire::ConfigSnapshot) -> Option<UserConfig> {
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
pub(super) fn snapshot_reasoning_effort(effort: &str) -> Option<nxa_core::ReasoningEffort> {
    match effort {
        "none" => Some(nxa_core::ReasoningEffort::Disabled),
        "low" => Some(nxa_core::ReasoningEffort::Low),
        _ => None,
    }
}
