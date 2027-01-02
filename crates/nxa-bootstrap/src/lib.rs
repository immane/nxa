//! Production process initialization shared by transport frontends.
//!
//! This crate resolves user configuration and operational settings, applies
//! launch constraints, opens the explicitly selected session store, and
//! returns typed failures. It never prints, reads stdin, binds sockets,
//! terminates the process, or constructs a transport.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    feature = "windows-beta"
))]
use nxa_config::WindowsConfigStore;
#[cfg(unix)]
use nxa_config::projects::path_near_config;
use nxa_config::projects::{ProjectCatalog, ProjectError};
use nxa_config::{
    ConfigError, EffectiveSettings, SettingsProfile, UserConfig, load, load_settings, resolve_path,
};
use nxa_runtime::SessionStoreHandle;

pub mod delegation;
pub mod inbox;
pub mod instructions;
pub mod session;

pub use nxa_config::{ExecutionMode, ServerToolsMode};

/// Default loopback port.
pub const DEFAULT_PORT: u16 = 8471;

/// Parsed command-line overrides that select production initialization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchRequest {
    pub config: Option<String>,
    pub base_config: Option<PathBuf>,
    pub config_overlays: Vec<PathBuf>,
    pub network_access: Option<bool>,
    pub windows_beta: bool,
    pub port: Option<u16>,
    pub tools: Option<ServerToolsMode>,
    pub strict_tools: bool,
    pub permission_mode: Option<nxa_config::PermissionMode>,
    pub tools_root: Option<String>,
    pub execution: Option<ExecutionMode>,
    pub gateway_image: Option<String>,
    pub workload_image: Option<String>,
    pub auth_token_env: Option<String>,
    pub benchmark_pilot: bool,
    pub session_store: Option<String>,
    /// Overrides the profile selected from `benchmark_pilot` (Server) when set.
    pub settings_profile: Option<SettingsProfile>,
}

/// A non-fatal startup notice that the caller reports on stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootstrapNotice {
    /// No explicit, environment, or platform configuration path exists.
    NoConfigurationPath,
    /// The resolved path does not contain a configuration file.
    MissingConfigurationFile(PathBuf),
}

impl std::fmt::Display for BootstrapNotice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConfigurationPath => {
                formatter.write_str("no configuration path is available; using built-in defaults")
            }
            Self::MissingConfigurationFile(path) => write!(
                formatter,
                "no configuration file at {}; using built-in defaults",
                path.display()
            ),
        }
    }
}

/// Configuration and settings resolved by [`load_configuration`].
pub struct LoadedConfiguration {
    config: UserConfig,
    config_path: Option<PathBuf>,
    settings: EffectiveSettings,
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    managed_config: Option<WindowsConfigStore>,
    notices: Vec<BootstrapNotice>,
}

impl LoadedConfiguration {
    /// Returns the loaded user configuration document.
    #[must_use]
    pub fn config(&self) -> &UserConfig {
        &self.config
    }

    /// Returns the path the user configuration was read from, when one was
    /// selected. A missing file still reports its resolved path.
    #[must_use]
    pub fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    /// Returns the effective operational settings.
    #[must_use]
    pub fn settings(&self) -> &EffectiveSettings {
        &self.settings
    }

    /// Takes the startup notices so the caller can report each one.
    pub fn take_notices(&mut self) -> Vec<BootstrapNotice> {
        std::mem::take(&mut self.notices)
    }

    /// Takes the managed Windows configuration store, when one was loaded.
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    pub fn take_managed_configuration(&mut self) -> Option<WindowsConfigStore> {
        self.managed_config.take()
    }
}

/// Production launch options after CLI, settings, and defaults are combined.
pub struct ResolvedLaunch {
    pub config: UserConfig,
    pub config_path: Option<PathBuf>,
    pub settings: EffectiveSettings,
    pub port: u16,
    pub tools_real: bool,
    pub strict_tools: bool,
    pub tools_root: Option<String>,
    pub auth_token_env: Option<String>,
    pub session_store: Option<String>,
    pub execution: ExecutionMode,
    pub gateway_image: Option<String>,
    pub workload_image: Option<String>,
    pub benchmark_pilot: bool,
    pub windows_beta: bool,
    pub project_catalog: ProjectCatalog,
    pub projects_path: Option<PathBuf>,
}

/// An opened, explicitly selected session store.
pub struct OpenedSessionStore {
    /// Handle attached to each subsequently created runtime.
    pub handle: SessionStoreHandle,
    /// Store directory used for adjacent session-project bindings.
    pub directory: String,
}

/// Typed bootstrap failure. The caller maps each variant to its established
/// diagnostic stream, message, and exit status.
#[derive(Debug)]
pub enum BootstrapError {
    /// The configuration file exists but cannot be loaded.
    Configuration { error: ConfigError, path: PathBuf },
    /// Operational settings are invalid. Missing-configuration notices were
    /// already collected before this failure.
    InvalidOperationalSettings {
        error: ConfigError,
        notices: Vec<BootstrapNotice>,
    },
    /// Windows Beta requires real strict tools and an explicit project.
    WindowsBetaRequiresStrictStartupProject,
    /// The Windows provider configuration needs a valid absolute project.
    WindowsProviderConfigurationNeedsStartupProject,
    /// The startup project cannot be bound for Windows configuration.
    WindowsStartupProjectCannotBeBound,
    /// The managed Windows configuration store failed.
    WindowsConfigurationStore { error: ConfigError },
    /// The explicit Windows provider document does not exist.
    WindowsProviderDocumentNotFound,
    /// The explicit Windows provider document cannot be loaded.
    WindowsProviderDocument { error: ConfigError },
    /// The Windows provider document uses a stored credential.
    WindowsProviderConfigurationRequiresEnvironmentCredentials,
    /// The execution, tools, and image combination is invalid.
    InvalidLaunchSelection,
    /// Static, field-only diagnostic from local permission resolution.
    PermissionMode(&'static str),
    /// Native Windows only accepts real strict read/list tools.
    WindowsRealToolsRequireStrict,
    /// Native Windows binds session history through the verified checkout
    /// store, never an arbitrary storage path.
    WindowsSessionStorePathUnsupported,
    /// The project catalog cannot be loaded.
    ProjectCatalog { error: ProjectError, path: PathBuf },
    /// Container execution was selected in a local-only build.
    ContainerFeatureDisabled,
    /// A selected container image lacks an immutable digest.
    ContainerImageDigest,
    /// The explicit session store cannot be opened or locked. The detail is
    /// one of the store's static safe diagnostics, never raw I/O text.
    SessionStoreUnavailable { detail: String },
    /// The automatic directory session store cannot be opened or locked.
    DirectorySessionStoreUnavailable { detail: String },
}

/// Loads the user configuration, selects the operational profile, loads
/// settings, and applies the CLI tool-network override. On native Windows
/// Beta this also binds the deferred managed configuration once the launch
/// selection has been validated.
pub fn load_configuration(request: &LaunchRequest) -> Result<LoadedConfiguration, BootstrapError> {
    let loaded = load_unbound_configuration(request)?;
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    if request.windows_beta {
        return bind_windows_configuration(request, loaded);
    }
    Ok(loaded)
}

fn load_unbound_configuration(
    request: &LaunchRequest,
) -> Result<LoadedConfiguration, BootstrapError> {
    let (config, config_path, notices) = load_initial_configuration(request)?;
    let profile = request
        .settings_profile
        .unwrap_or(if request.benchmark_pilot {
            SettingsProfile::Benchmark
        } else {
            SettingsProfile::Server
        });
    let mut settings = match load_settings(
        profile,
        request.base_config.as_deref(),
        &request.config_overlays,
    ) {
        Ok(settings) => settings,
        Err(error) => {
            return Err(BootstrapError::InvalidOperationalSettings { error, notices });
        }
    };
    settings.override_tool_network(request.network_access);
    let launch = settings.launch();
    let real = request.tools.or(launch.server_tools) == Some(ServerToolsMode::Real);
    let local = request.execution.or(launch.execution) != Some(ExecutionMode::Container);
    settings
        .resolve_permission_mode(request.permission_mode, request.strict_tools, real && local)
        .map_err(BootstrapError::PermissionMode)?;
    Ok(LoadedConfiguration {
        config,
        config_path,
        settings,
        #[cfg(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc",
            feature = "windows-beta"
        ))]
        managed_config: None,
        notices,
    })
}

/// Only for the authenticated V2 desktop owner. Bind the same root for
/// provider storage, managed history and tools, using one settings snapshot.
#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    feature = "windows-beta"
))]
pub fn load_windows_desktop_configuration(
    request: &mut LaunchRequest,
) -> Result<LoadedConfiguration, BootstrapError> {
    let loaded = load_unbound_configuration(request)?;
    let options = resolve_launch_options(request, &loaded.settings);
    if !request.windows_beta || options.port != 0 || options.auth_token_env.is_some() {
        return Err(BootstrapError::WindowsBetaRequiresStrictStartupProject);
    }
    if options.tools_root.is_none() {
        if !valid_windows_beta_mode(request, &options) {
            return Err(BootstrapError::WindowsBetaRequiresStrictStartupProject);
        }
        let root = nxa_config::projects::default_workspace()
            .ok_or(BootstrapError::WindowsStartupProjectCannotBeBound)?;
        request.tools_root = Some(
            root.into_os_string()
                .into_string()
                .map_err(|_| BootstrapError::WindowsStartupProjectCannotBeBound)?,
        );
    }
    bind_windows_configuration(request, loaded)
}

#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    feature = "windows-beta"
))]
fn bind_windows_configuration(
    request: &LaunchRequest,
    mut loaded: LoadedConfiguration,
) -> Result<LoadedConfiguration, BootstrapError> {
    let options = resolve_launch_options(request, &loaded.settings);
    ensure_windows_beta_selection(request, &options)?;
    if let Some(path) = resolve_path(request.config.as_deref()) {
        loaded.config = load_windows_provider_document(&path)?;
        loaded.config_path = Some(path);
    } else {
        let store = windows_config_store(
            options
                .tools_root
                .as_deref()
                .expect("validated startup project"),
        )?;
        loaded.config = store
            .load()
            .map_err(|error| BootstrapError::WindowsConfigurationStore { error })?
            .unwrap_or_else(UserConfig::default_config);
        loaded.managed_config = Some(store);
    }
    Ok(loaded)
}

fn load_initial_configuration(
    request: &LaunchRequest,
) -> Result<(UserConfig, Option<PathBuf>, Vec<BootstrapNotice>), BootstrapError> {
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    if request.windows_beta {
        // The managed configuration is bound after launch-option resolution,
        // once an explicit startup project has been validated.
        return Ok((UserConfig::default_config(), None, Vec::new()));
    }
    load_user_config(request.config.as_deref())
}

fn load_user_config(
    explicit: Option<&str>,
) -> Result<(UserConfig, Option<PathBuf>, Vec<BootstrapNotice>), BootstrapError> {
    let Some(path) = resolve_path(explicit) else {
        return Ok((
            UserConfig::default_config(),
            None,
            vec![BootstrapNotice::NoConfigurationPath],
        ));
    };
    match load(&path) {
        Ok(Some(config)) => Ok((config, Some(path), Vec::new())),
        Ok(None) => Ok((
            UserConfig::default_config(),
            Some(path.clone()),
            vec![BootstrapNotice::MissingConfigurationFile(path)],
        )),
        Err(error) => Err(BootstrapError::Configuration { error, path }),
    }
}

#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    feature = "windows-beta"
))]
fn load_windows_provider_document(source: &std::path::Path) -> Result<UserConfig, BootstrapError> {
    match load(source) {
        Ok(Some(config)) => Ok(config),
        Ok(None) => Err(BootstrapError::WindowsProviderDocumentNotFound),
        Err(error) => Err(BootstrapError::WindowsProviderDocument { error }),
    }
}

#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    feature = "windows-beta"
))]
fn windows_config_store(project: &str) -> Result<WindowsConfigStore, BootstrapError> {
    let root = std::path::absolute(project)
        .map_err(|_| BootstrapError::WindowsProviderConfigurationNeedsStartupProject)?;
    if nxa_tools::windows_workspace_read_tools(&root, &nxa_config::ToolsSettings::default())
        .is_err()
    {
        return Err(BootstrapError::WindowsStartupProjectCannotBeBound);
    }
    WindowsConfigStore::open_for_project(&root)
        .map_err(|error| BootstrapError::WindowsConfigurationStore { error })
}

/// Loads, validates, and initializes the managed Windows provider document.
#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    feature = "windows-beta"
))]
pub fn initialize_windows_configuration(source: &str, project: &str) -> Result<(), BootstrapError> {
    let config = load_windows_provider_document(std::path::Path::new(source))?;
    if config.providers().iter().any(|provider| {
        matches!(
            &provider.credential,
            nxa_config::CredentialRef::Stored { .. }
        )
    }) {
        return Err(BootstrapError::WindowsProviderConfigurationRequiresEnvironmentCredentials);
    }
    windows_config_store(project)?
        .initialize(&config)
        .map_err(|error| BootstrapError::WindowsConfigurationStore { error })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchOptions {
    port: u16,
    tools_real: bool,
    strict_tools: bool,
    tools_root: Option<String>,
    auth_token_env: Option<String>,
    session_store: Option<String>,
    execution: ExecutionMode,
}

fn resolve_launch_options(
    request: &LaunchRequest,
    settings: &nxa_config::EffectiveSettings,
) -> LaunchOptions {
    let launch = settings.launch();
    LaunchOptions {
        port: request.port.or(launch.server_port).unwrap_or(DEFAULT_PORT),
        tools_real: request
            .tools
            .or(launch.server_tools)
            .is_some_and(|mode| mode == ServerToolsMode::Real),
        strict_tools: request.strict_tools
            || launch.strict_tools.unwrap_or(false)
            || settings.permission_mode() == Some(nxa_config::PermissionMode::Strict),
        tools_root: request
            .tools_root
            .clone()
            .or_else(|| launch.tools_root.clone()),
        auth_token_env: request
            .auth_token_env
            .clone()
            .or_else(|| launch.auth_token_env.clone()),
        session_store: request
            .session_store
            .clone()
            .or_else(|| launch.session_store.clone()),
        execution: request.execution.unwrap_or(match launch.execution {
            Some(ExecutionMode::Container) => ExecutionMode::Container,
            Some(ExecutionMode::Local) | None => ExecutionMode::Local,
        }),
    }
}

fn valid_startup_selection(
    execution: ExecutionMode,
    tools_real: bool,
    strict_tools: bool,
    tools_root: Option<&str>,
    gateway_image: Option<&str>,
    workload_image: Option<&str>,
    benchmark_pilot: bool,
) -> bool {
    if execution == ExecutionMode::Container
        && (!tools_real
            || strict_tools
            || tools_root.is_some_and(str::is_empty)
            || gateway_image.is_none()
            || workload_image.is_none())
    {
        return false;
    }
    if benchmark_pilot && (execution != ExecutionMode::Container || !tools_real || strict_tools) {
        return false;
    }
    !(execution == ExecutionMode::Local && (gateway_image.is_some() || workload_image.is_some()))
}

fn valid_windows_beta_mode(request: &LaunchRequest, options: &LaunchOptions) -> bool {
    options.tools_real
        && options.strict_tools
        && options.execution == ExecutionMode::Local
        && options.session_store.is_none()
        && !request.benchmark_pilot
}

fn ensure_windows_beta_selection(
    request: &LaunchRequest,
    options: &LaunchOptions,
) -> Result<(), BootstrapError> {
    if request.windows_beta
        && (options.tools_root.is_none() || !valid_windows_beta_mode(request, options))
    {
        return Err(BootstrapError::WindowsBetaRequiresStrictStartupProject);
    }
    Ok(())
}

/// Resolves CLI, settings, and default launch options, applies platform
/// constraints, resolves container images, loads the project catalog, and
/// validates the complete startup selection.
pub fn resolve_launch(
    loaded: &LoadedConfiguration,
    request: &LaunchRequest,
) -> Result<ResolvedLaunch, BootstrapError> {
    let config = loaded.config.clone();
    let config_path = loaded.config_path.clone();
    let settings = loaded.settings.clone();
    let options = resolve_launch_options(request, &settings);
    ensure_windows_beta_selection(request, &options)?;
    let gateway_image = request.gateway_image.clone().or_else(|| {
        (options.execution == ExecutionMode::Container)
            .then(|| config.gateway_image().map(str::to_owned))
            .flatten()
    });
    let workload_image = request.workload_image.clone().or_else(|| {
        (options.execution == ExecutionMode::Container)
            .then(|| config.workload_image().map(str::to_owned))
            .flatten()
    });
    if !valid_startup_selection(
        options.execution,
        options.tools_real,
        options.strict_tools,
        options.tools_root.as_deref(),
        gateway_image.as_deref(),
        workload_image.as_deref(),
        request.benchmark_pilot,
    ) {
        return Err(BootstrapError::InvalidLaunchSelection);
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        if options.execution != ExecutionMode::Local
            || request.benchmark_pilot
            || (options.tools_real && !options.strict_tools)
        {
            return Err(BootstrapError::WindowsRealToolsRequireStrict);
        }
        if options.session_store.is_some() {
            return Err(BootstrapError::WindowsSessionStorePathUnsupported);
        }
    }
    #[cfg(unix)]
    let projects_path = options
        .tools_real
        .then(|| config_path.as_ref().map(|path| path_near_config(path)))
        .flatten();
    #[cfg(not(unix))]
    let projects_path = None::<PathBuf>;
    let project_catalog = match projects_path.as_deref() {
        Some(path) => match ProjectCatalog::load(path) {
            Ok(Some(catalog)) => catalog,
            Ok(None) => ProjectCatalog::default(),
            Err(error) => {
                return Err(BootstrapError::ProjectCatalog {
                    error,
                    path: path.to_owned(),
                });
            }
        },
        None => ProjectCatalog::default(),
    };
    #[cfg(not(feature = "container"))]
    if options.execution == ExecutionMode::Container {
        return Err(BootstrapError::ContainerFeatureDisabled);
    }
    #[cfg(feature = "container")]
    if options.execution == ExecutionMode::Container {
        for image in [gateway_image.as_deref(), workload_image.as_deref()] {
            if let Some(image) = image
                && !valid_image_reference(image)
            {
                return Err(BootstrapError::ContainerImageDigest);
            }
        }
    }
    Ok(ResolvedLaunch {
        config,
        config_path,
        settings,
        port: options.port,
        tools_real: options.tools_real,
        strict_tools: options.strict_tools,
        tools_root: options.tools_root,
        auth_token_env: options.auth_token_env,
        session_store: options.session_store,
        execution: options.execution,
        gateway_image,
        workload_image,
        benchmark_pilot: request.benchmark_pilot,
        windows_beta: request.windows_beta,
        project_catalog,
        projects_path,
    })
}

#[cfg(feature = "container")]
fn valid_image_reference(image: &str) -> bool {
    if image.is_empty() || image.bytes().any(|b| b.is_ascii_whitespace() || b == 0) {
        return false;
    }
    if let Some(digest) = image.strip_prefix("sha256:") {
        return digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let (_, digest) = match image.split_once('@') {
        Some(value) => value,
        None => return false,
    };
    digest.starts_with("sha256:")
        && digest.len() == 71
        && digest[7..].bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(all(unix, feature = "container"))]
pub use nxa_container::validate_backend_location;

/// Resolves a mutable local Docker reference to the immutable local image ID.
///
/// This inspects only the local daemon and never pulls or builds an image. The
/// same resolver is used by the in-process TUI and the `--stdio` child so both
/// transports accept the same startup references.
#[cfg(all(unix, feature = "container"))]
pub fn resolve_local_image(reference: &str) -> Result<String, String> {
    nxa_container::resolve_local_image(reference).map_err(|error| error.to_string())
}

/// Windows managed checkout opening intent.
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsHistoryMode {
    Normal,
    Maintenance,
}

/// The single verified Windows checkout opener. It resolves the Known Folder
/// and checkout identity from `project`; it never accepts a serialized store
/// path.
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
pub fn open_windows_managed_history(
    project: &Path,
    mode: WindowsHistoryMode,
) -> Result<nxa_session::WindowsManagedStore, BootstrapError> {
    let project = absolute_windows_workspace(project)?;
    let store = match mode {
        WindowsHistoryMode::Normal => nxa_session::WindowsManagedStore::open(&project),
        WindowsHistoryMode::Maintenance => {
            nxa_session::WindowsManagedStore::open_maintenance(&project)
        }
    };
    store.map_err(|error| BootstrapError::SessionStoreUnavailable {
        detail: error.message().to_owned(),
    })
}

/// The read-only Windows opener for inspection and dry-run previews. It never
/// creates the private root, lock files or metadata.
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
pub fn open_windows_managed_inspection(
    project: &Path,
) -> Result<nxa_session::WindowsHistoryInspection, BootstrapError> {
    let project = absolute_windows_workspace(project)?;
    nxa_session::WindowsHistoryInspection::open_existing(&project).map_err(|error| {
        BootstrapError::SessionStoreUnavailable {
            detail: error.message().to_owned(),
        }
    })
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn absolute_windows_workspace(project: &Path) -> Result<PathBuf, BootstrapError> {
    std::path::absolute(project).map_err(|_| BootstrapError::SessionStoreUnavailable {
        detail: "session workspace is unavailable".to_owned(),
    })
}

/// Opens a shared metadata handle on macOS and Linux. Native Windows uses the
/// verified checkout opener with a workspace; explicit directory paths fail
/// closed instead of selecting an arbitrary store location.
pub fn open_session_store(
    resolved: &ResolvedLaunch,
) -> Result<Option<OpenedSessionStore>, BootstrapError> {
    open_server_history(resolved.session_store.as_deref())
}

/// Only the multi-project host keeps an unscoped metadata handle. It must
/// select a project separately for every new or restored Runtime.
pub fn open_server_history(
    directory: Option<&str>,
) -> Result<Option<OpenedSessionStore>, BootstrapError> {
    let Some(directory) = directory else {
        return Ok(None);
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let store = nxa_session::DirectorySessionStore::open_unix(
            Path::new(directory),
            nxa_session::UnixStoreMode::Normal,
        );
        let store = store.map_err(|error| BootstrapError::SessionStoreUnavailable {
            detail: error.message().to_owned(),
        })?;
        Ok(Some(OpenedSessionStore {
            handle: SessionStoreHandle::new(Box::new(store)),
            directory: directory.to_owned(),
        }))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = directory;
        Err(BootstrapError::SessionStoreUnavailable {
            detail: "explicit session history paths are unavailable on Windows".to_owned(),
        })
    }
}

/// Resolve an explicitly selected catalog entry from a fresh host snapshot.
/// The reserved default uses the startup jail and never a catalog override.
pub fn project_workspace<'a>(
    catalog: &'a ProjectCatalog,
    id: &str,
) -> Result<&'a Path, &'static str> {
    let project = catalog.find(id).ok_or("project is unknown")?;
    if !project.available() {
        return Err("project path is unavailable");
    }
    Ok(&project.path)
}

pub fn project_history(
    store: Option<&SessionStoreHandle>,
    project: Option<&str>,
) -> Result<Option<SessionStoreHandle>, nxa_core::AgentError> {
    store
        .map(|store| {
            store.project_handle(Some(
                project.unwrap_or(nxa_config::projects::DEFAULT_PROJECT_ID),
            ))
        })
        .transpose()
}

/// Opens the automatic directory session store under `directory` and wraps it
/// for runtimes. Unified stores acquire writer leases per session.
pub fn open_directory_session_store(
    directory: &Path,
) -> Result<SessionStoreHandle, BootstrapError> {
    open_directory_session_store_with_source(directory, None)
}

/// Called only for an interactive TUI launch, never for a history lookup.
/// Returns true only to the process that published the new catalog entry.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn onboard_tui_workspace(
    source: &nxa_session::SharedHistorySource,
) -> Result<bool, nxa_core::AgentError> {
    use nxa_core::{AgentError, ErrorCategory, RetryGuidance};
    let failure = |message: &'static str| {
        AgentError::new(
            ErrorCategory::StorageFailure,
            message,
            RetryGuidance::DoNotRetry,
        )
        .expect("static project diagnostic")
    };
    let (workspace, mapping) = source.workspace_binding()?;
    if mapping.lookup(workspace)?.is_some() {
        return Ok(false);
    }
    let path = mapping.catalog.as_deref().ok_or_else(|| {
        failure("set session.shared_projects to the selected store's project catalog")
    })?;
    let catalog_error = |error: ProjectError| failure(error.message());
    ProjectCatalog::try_update(
        path,
        |catalog| {
            // A concurrent launcher may have registered this root since lookup.
            if catalog.projects().iter().any(|p| p.path == workspace) {
                return Ok(false);
            }
            let project = catalog.add("", workspace).map_err(catalog_error)?;
            if project.path != workspace {
                return Err(failure("workspace changed during registration"));
            }
            source.validate_new_project(&project.id)?;
            Ok(true)
        },
        catalog_error,
    )
}

pub struct WorkspaceHistory {
    pub handle: SessionStoreHandle,
    /// Local legacy status is independent of a selected shared source.
    pub local_directory: PathBuf,
    pub added: bool,
    /// Whether an unsupported legacy session-store file (`session-store.json`)
    /// is present in the local history directory.
    pub legacy_present: bool,
}

/// A requested default history location must resolve. Ephemeral hosts skip
/// this operation. Registration is allowed only during interactive startup.
/// `workspace` is the verified project selection used by the native Windows
/// checkout store; Unix keeps resolving its shared source as before.
pub fn open_workspace_history(
    directory: Option<&Path>,
    source: Option<nxa_session::SharedHistorySource>,
    interactive: bool,
    workspace: Option<&Path>,
) -> std::io::Result<WorkspaceHistory> {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (source, interactive);
        if directory.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "explicit session history paths are unavailable on Windows; use --history-default with --tools-root DIR",
            ));
        }
        let project = workspace.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Windows managed session history requires a verified workspace (--tools-root DIR)",
            )
        })?;
        let store =
            open_windows_managed_history(project, WindowsHistoryMode::Normal).map_err(|error| {
                match error {
                    BootstrapError::SessionStoreUnavailable { detail } => {
                        std::io::Error::other(detail)
                    }
                    _ => std::io::Error::other("history store is unavailable"),
                }
            })?;
        Ok(WorkspaceHistory {
            handle: SessionStoreHandle::new(Box::new(store)),
            local_directory: project.to_path_buf(),
            added: false,
            legacy_present: false,
        })
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let _ = workspace;
        let local_directory = directory
            .map(Path::to_owned)
            .or_else(nxa_session::default_data_dir)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "private local session storage is unavailable on this platform",
                )
            })?;
        let legacy_present = local_directory.join("session-store.json").is_file();
        let added = match source.as_ref() {
            Some(source) if interactive => onboard_tui_workspace(source).map_err(|error| {
                std::io::Error::other(format!("workspace onboarding failed: {}", error.message()))
            })?,
            _ => false,
        };
        let handle = open_directory_session_store_with_source(&local_directory, source).map_err(
            |error| match error {
                BootstrapError::DirectorySessionStoreUnavailable { detail } => {
                    std::io::Error::other(detail)
                }
                _ => std::io::Error::other("history store is unavailable"),
            },
        )?;
        Ok(WorkspaceHistory {
            handle,
            local_directory,
            added,
            legacy_present,
        })
    }
}

/// Both TUI transports use the same store owner for local and shared history.
pub fn open_directory_session_store_with_source(
    directory: &Path,
    source: Option<nxa_session::SharedHistorySource>,
) -> Result<SessionStoreHandle, BootstrapError> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let store = match source {
            Some(source) => source.open_unified(directory),
            None => nxa_session::DirectorySessionStore::open_unix(
                directory,
                nxa_session::UnixStoreMode::Normal,
            )
            .and_then(|store| store.for_project("default")),
        }
        .map_err(|e| BootstrapError::DirectorySessionStoreUnavailable {
            detail: e.message().to_owned(),
        })?;
        Ok(SessionStoreHandle::new(Box::new(store)))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (directory, source);
        Err(BootstrapError::DirectorySessionStoreUnavailable {
            detail: "explicit directory session stores are unavailable on Windows; open a verified checkout workspace instead".to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn onboarding_preserves_bindings_and_rejects_orphaned_history() {
        use nxa_core::{SessionCheckpoint, SessionId, SessionStore};
        use nxa_session::SharedHistorySource;
        use std::fs;

        let root = PathBuf::from(request().config.unwrap());
        let first = root.join("first");
        let second = root.join("second");
        let catalog = root.join("projects.json");
        let store = root.join("sessions");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir(&second).unwrap();
        let source = |path: &Path, default| {
            SharedHistorySource::scoped(
                Some(store.clone()),
                Some(path),
                Some(catalog.clone()),
                default,
            )
        };
        let a = source(&first, None);
        let b = source(&second, None);
        let mapped = source(&first, Some(first.clone()));
        assert!(!onboard_tui_workspace(&mapped).unwrap());
        assert!(a.open_unified(&store).is_err());
        assert!(!catalog.exists());
        assert!(onboard_tui_workspace(&a).unwrap());
        assert!(!onboard_tui_workspace(&a).unwrap());
        assert!(onboard_tui_workspace(&mapped).is_err());
        let id = SessionId::new("saved").unwrap();
        let checkpoint = SessionCheckpoint::new(
            id.clone(),
            nxa_core::STORE_FORMAT_REVISION,
            0,
            vec![],
            "test",
        )
        .unwrap();
        let mut writer = a.open_unified(&store).unwrap();
        writer.save_checkpoint(&checkpoint).unwrap();
        drop(writer);
        let original = fs::read(&catalog).unwrap();
        fs::remove_file(&catalog).unwrap();
        assert!(
            onboard_tui_workspace(&b)
                .unwrap_err()
                .message()
                .contains("already has history")
        );
        assert!(!catalog.exists());
        fs::write(&catalog, original).unwrap();
        assert!(onboard_tui_workspace(&b).unwrap());
        assert!(b.open_unified(&store).unwrap().saved_identity(&id).is_err());
        let app = nxa_session::DirectorySessionStore::open_unified(&store).unwrap();
        let mut resumed = app.for_project("project-1").unwrap();
        resumed.prepare_restore(&id).unwrap();
        resumed.finish_restore(&id, false);
        fs::remove_dir(&first).unwrap();
        assert!(!onboard_tui_workspace(&b).unwrap());
        assert!(a.open_unified(&store).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn onboarding_requires_a_valid_catalog_and_matching_custom_store() {
        use nxa_session::SharedHistorySource;
        use std::fs;

        let root = PathBuf::from(request().config.unwrap());
        fs::create_dir(&root).unwrap();
        let catalog = root.join("projects.json");
        let store = root.join("sessions");
        let source =
            |path| SharedHistorySource::scoped(Some(store.clone()), Some(&root), path, None);
        assert!(
            onboard_tui_workspace(&source(None))
                .unwrap_err()
                .message()
                .contains("shared_projects")
        );
        fs::write(&catalog, b"broken").unwrap();
        assert!(onboard_tui_workspace(&source(Some(catalog.clone()))).is_err());
        assert_eq!(fs::read(&catalog).unwrap(), b"broken");
        assert!(!store.exists());
        fs::remove_dir_all(root).unwrap();
    }

    fn request() -> LaunchRequest {
        let absent = std::env::temp_dir().join(format!(
            "nxa-bootstrap-absent-config-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        LaunchRequest {
            config: Some(absent.display().to_string()),
            base_config: None,
            config_overlays: Vec::new(),
            network_access: None,
            windows_beta: false,
            port: None,
            tools: None,
            strict_tools: false,
            permission_mode: None,
            tools_root: None,
            execution: None,
            gateway_image: None,
            workload_image: None,
            auth_token_env: None,
            benchmark_pilot: false,
            session_store: None,
            settings_profile: None,
        }
    }

    struct Fixture {
        directory: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let directory = std::env::temp_dir().join(format!(
                "nxa-bootstrap-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            Self { directory }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.directory.join(name)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    fn resolve(config: &LaunchRequest) -> Result<ResolvedLaunch, BootstrapError> {
        let loaded = load_configuration(config)?;
        resolve_launch(&loaded, config)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn assembled_restore_competes_for_a_session_lease_without_starting_a_run() {
        use crate::session::{
            SessionAssembly, SessionToolsRequest, ToolsMode, prepare_provider, restore_history,
        };
        use nxa_core::{CommandReply, RequestId, SessionCheckpoint, SessionId, SessionStore};
        use std::sync::Arc;

        let fixture = Fixture::new("assembly");
        let store =
            nxa_session::DirectorySessionStore::open_unified(&fixture.path("store")).unwrap();
        let session = SessionId::new("saved").unwrap();
        let mut writer = store.for_project("default").unwrap();
        let checkpoint = SessionCheckpoint::new(
            session.clone(),
            nxa_core::STORE_FORMAT_REVISION,
            0,
            vec![],
            "test",
        )
        .unwrap();
        writer.save_checkpoint(&checkpoint).unwrap();
        let history = SessionStoreHandle::new(Box::new(store.for_project("default").unwrap()));
        let assemble = || {
            let limits = nxa_config::SettingsProfile::Server.default_limits();
            let (adapter, binding) = prepare_provider(
                &nxa_config::UserConfig::default_config(),
                nxa_config::presets::FREE.id,
                Some("free/Vireonix/auto"),
                &nxa_config::ProviderSettings::default(),
                &limits,
                |_, _| panic!("Free must not resolve operator credentials"),
            )
            .unwrap();
            assert!(binding.is_none());
            SessionAssembly::prepare(SessionToolsRequest {
                mode: &ToolsMode::Disabled,
                project_root: None,
                settings: &nxa_config::ToolsSettings::default(),
                mutation_ownership: None,
                desktop_launcher: false,
            })
            .unwrap()
            .build(limits, Arc::new(adapter), Some(history.clone()), "", None)
            .unwrap()
        };
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        executor.block_on(async {
            let (first, _events) = assemble();
            let (second, _other_events) = assemble();
            let restore = async |runtime: &nxa_runtime::Runtime, request: &str| {
                let response =
                    restore_history(runtime, RequestId::new(request).unwrap(), session.clone())
                        .await;
                assert!(response.run().is_none());
                assert!(!runtime.has_unconfirmed_work().await);
                response.reply()
            };
            assert_eq!(restore(&first, "busy").await, CommandReply::Rejected);
            drop(writer);
            assert_eq!(restore(&first, "retry").await, CommandReply::Accepted);
            assert_eq!(restore(&second, "compete").await, CommandReply::Rejected);
            // Simulate a blocking store worker outliving its client. The
            // actual runtime cancellation path is covered by
            // interrupted_store_worker_is_owned_and_does_not_block_runtime_state.
            let handle = first.session_store_handle().unwrap();
            let saved = session.clone();
            let (release, wait) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                wait.recv().unwrap();
                handle.load_session(&saved).unwrap();
            });
            drop(first);
            assert_eq!(restore(&second, "draining").await, CommandReply::Rejected);
            assert!(history.delete_session(&session).is_err());
            release.send(()).unwrap();
            worker.join().unwrap();
            assert_eq!(restore(&second, "handoff").await, CommandReply::Accepted);
        });
    }

    fn failure(result: Result<ResolvedLaunch, BootstrapError>) -> BootstrapError {
        match result {
            Ok(_) => panic!("expected a bootstrap failure"),
            Err(error) => error,
        }
    }

    #[test]
    fn missing_configuration_is_a_notice_and_invalid_configuration_fails() {
        let fixture = Fixture::new("config");
        let missing = fixture.path("missing.json");
        let mut missing_request = request();
        missing_request.config = Some(missing.display().to_string());
        let mut loaded = load_configuration(&missing_request).unwrap();
        assert_eq!(
            loaded.take_notices(),
            vec![BootstrapNotice::MissingConfigurationFile(missing.clone())]
        );
        assert_eq!(loaded.settings().launch().server_port, Some(DEFAULT_PORT));

        let invalid = fixture.path("invalid.json");
        std::fs::write(&invalid, "not-json").unwrap();
        let mut invalid_request = request();
        invalid_request.config = Some(invalid.display().to_string());
        match load_configuration(&invalid_request) {
            Err(BootstrapError::Configuration { path, .. }) => assert_eq!(path, invalid),
            Ok(_) => panic!("invalid configuration must fail"),
            Err(other) => panic!("expected invalid configuration, got {other:?}"),
        }
    }

    #[test]
    fn default_launch_disables_tools_and_projects() {
        let resolved = resolve(&request()).unwrap();
        assert!(!resolved.tools_real);
        assert!(!resolved.strict_tools);
        assert!(resolved.tools_root.is_none());
        assert!(resolved.projects_path.is_none());
        assert!(resolved.project_catalog.projects().is_empty());
        assert_eq!(resolved.execution, ExecutionMode::Local);
    }

    #[test]
    fn disabled_tools_ignore_workspace_configuration_and_reject_legacy_fake() {
        let fixture = Fixture::new("tools-none");
        let base = fixture.path("base.jsonc");
        let config_path = fixture.path("config.json");
        std::fs::write(
            &config_path,
            nxa_config::UserConfig::default_config().to_json(),
        )
        .unwrap();
        std::fs::write(fixture.path("projects.json"), b"not-json").unwrap();
        let mut request = request();
        request.config = Some(config_path.display().to_string());
        request.base_config = Some(base.clone());

        std::fs::write(
            &base,
            r#"{"revision":1,"defaults":{"launch":{"server_tools":"none","tools_root":"configured-root","strict_tools":true}}}"#,
        )
        .unwrap();
        let resolved = resolve(&request).unwrap();
        assert!(!resolved.tools_real);
        assert_eq!(resolved.tools_root.as_deref(), Some("configured-root"));
        assert!(resolved.strict_tools);
        assert!(resolved.projects_path.is_none());
        assert!(resolved.project_catalog.projects().is_empty());

        std::fs::write(
            &base,
            r#"{"revision":1,"defaults":{"launch":{"server_tools":"real","tools_root":"configured-root"}}}"#,
        )
        .unwrap();
        request.tools = Some(ServerToolsMode::Disabled);
        let resolved = resolve(&request).unwrap();
        assert!(!resolved.tools_real);
        assert!(resolved.projects_path.is_none());
        assert!(resolved.project_catalog.projects().is_empty());

        std::fs::write(
            &base,
            r#"{"revision":1,"defaults":{"launch":{"server_tools":"fake"}}}"#,
        )
        .unwrap();
        match failure(resolve(&request)) {
            BootstrapError::InvalidOperationalSettings { error, .. } => {
                assert_eq!(error.message(), "server_tools fake was removed; use none")
            }
            other => panic!("expected legacy fake settings failure, got {other:?}"),
        }
    }

    #[test]
    fn settings_profile_override_selects_the_requested_profile() {
        let fixture = Fixture::new("profile");
        let base = fixture.path("base.jsonc");
        std::fs::write(
            &base,
            r#"{"revision":1,"profiles":{"tui":{"runtime":{"max_model_turns_per_run":111}},"server":{"runtime":{"max_model_turns_per_run":222}}}}"#,
        )
        .unwrap();
        let mut config = request();
        config.base_config = Some(base);

        let loaded = load_configuration(&config).unwrap();
        assert_eq!(loaded.settings().limits().max_model_turns_per_run, 222);

        let mut tui = config.clone();
        tui.settings_profile = Some(SettingsProfile::Tui);
        let loaded = load_configuration(&tui).unwrap();
        assert_eq!(loaded.settings().limits().max_model_turns_per_run, 111);

        let mut benchmark = config;
        benchmark.benchmark_pilot = true;
        let loaded = load_configuration(&benchmark).unwrap();
        assert_eq!(loaded.settings().limits().max_model_turns_per_run, 222);
    }

    #[cfg(unix)]
    #[test]
    fn opening_the_directory_session_store_keeps_the_underlying_failure() {
        let fixture = Fixture::new("directory-store");
        let directory = fixture.path("store");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let holder = {
            let first = open_directory_session_store(&directory).unwrap();
            let second = open_directory_session_store(&directory).unwrap();
            drop((first, second));
            let lock = std::fs::File::open(directory.join("session-store.lock")).unwrap();
            lock.try_lock().unwrap();
            lock
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let holder = open_directory_session_store(&directory).unwrap();
        match open_directory_session_store(&directory) {
            Err(BootstrapError::DirectorySessionStoreUnavailable { detail }) => {
                assert!(!detail.is_empty());
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                assert_eq!(detail, "session store already has a writer");
            }
            Ok(_) => panic!("an exclusive lock must reject another open"),
            Err(other) => panic!("expected a locked directory store, got {other:?}"),
        }
        drop(holder);
        drop(open_directory_session_store(&directory).unwrap());
    }

    #[test]
    fn invalid_operational_settings_are_reported() {
        let fixture = Fixture::new("settings");
        let base = fixture.path("base.jsonc");
        std::fs::write(
            &base,
            r#"{"revision":1,"defaults":{"runtime":{"max_tool_calls_per_run":0}}}"#,
        )
        .unwrap();
        let mut config = request();
        config.base_config = Some(base);
        match load_configuration(&config) {
            Err(BootstrapError::InvalidOperationalSettings { .. }) => {}
            Ok(_) => panic!("invalid settings must fail"),
            Err(other) => panic!("expected invalid settings, got {other:?}"),
        }
    }

    #[test]
    fn cli_launch_options_override_settings() {
        let fixture = Fixture::new("launch");
        let base = fixture.path("base.jsonc");
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        let launch = r#"{"revision":1,"defaults":{"launch":{"server_port":9300,"server_tools":"real","strict_tools":true,"tools_root":"configured-root","auth_token_env":"CONFIG_TOKEN","execution":"local"}}}"#;
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
        let launch = r#"{"revision":1,"defaults":{"launch":{"server_port":9300,"server_tools":"real","strict_tools":true,"tools_root":"configured-root","session_store":"configured-store","auth_token_env":"CONFIG_TOKEN","execution":"local"}}}"#;
        std::fs::write(&base, launch).unwrap();
        let mut configured = request();
        configured.base_config = Some(base.clone());
        let resolved = resolve(&configured).unwrap();
        assert_eq!(resolved.port, 9300);
        assert!(resolved.tools_real);
        assert!(resolved.strict_tools);
        assert_eq!(resolved.tools_root.as_deref(), Some("configured-root"));
        assert_eq!(resolved.auth_token_env.as_deref(), Some("CONFIG_TOKEN"));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert_eq!(resolved.session_store.as_deref(), Some("configured-store"));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        assert_eq!(resolved.session_store, None);
        assert_eq!(resolved.execution, ExecutionMode::Local);

        let mut explicit = request();
        explicit.base_config = Some(base);
        explicit.port = Some(9400);
        explicit.tools = Some(ServerToolsMode::Disabled);
        explicit.tools_root = Some("cli-root".to_owned());
        explicit.auth_token_env = Some("CLI_TOKEN".to_owned());
        explicit.execution = Some(ExecutionMode::Local);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            explicit.session_store = Some("cli-store".to_owned());
        }
        let resolved = resolve(&explicit).unwrap();
        assert_eq!(resolved.port, 9400);
        assert!(!resolved.tools_real);
        assert!(
            resolved.strict_tools,
            "CLI/config strict mode must not be weakened"
        );
        assert_eq!(resolved.tools_root.as_deref(), Some("cli-root"));
        assert!(
            resolved.projects_path.is_none(),
            "disabled tools must not load the operator project catalog"
        );
        assert_eq!(resolved.auth_token_env.as_deref(), Some("CLI_TOKEN"));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert_eq!(resolved.session_store.as_deref(), Some("cli-store"));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        assert_eq!(resolved.session_store, None);
        assert_eq!(resolved.execution, ExecutionMode::Local);
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        {
            let mut refused = explicit;
            refused.session_store = Some("cli-store".to_owned());
            assert!(matches!(
                resolve(&refused),
                Err(BootstrapError::WindowsSessionStorePathUnsupported)
            ));
        }
    }

    #[test]
    fn invalid_execution_tools_or_image_combination_is_rejected() {
        let mut config = request();
        config.execution = Some(ExecutionMode::Local);
        config.gateway_image = Some(format!("gateway@sha256:{}", "a".repeat(64)));
        match failure(resolve(&config)) {
            BootstrapError::InvalidLaunchSelection => {}
            other => panic!("expected invalid selection, got {other:?}"),
        }

        let mut container = request();
        container.execution = Some(ExecutionMode::Container);
        container.tools = Some(ServerToolsMode::Real);
        container.strict_tools = true;
        container.gateway_image = Some(format!("gateway@sha256:{}", "a".repeat(64)));
        container.workload_image = Some(format!("worker@sha256:{}", "b".repeat(64)));
        match failure(resolve(&container)) {
            BootstrapError::InvalidLaunchSelection => {}
            other => panic!("expected invalid selection, got {other:?}"),
        }

        let mut disabled_container = request();
        disabled_container.execution = Some(ExecutionMode::Container);
        disabled_container.tools = Some(ServerToolsMode::Disabled);
        disabled_container.gateway_image = Some(format!("gateway@sha256:{}", "a".repeat(64)));
        disabled_container.workload_image = Some(format!("worker@sha256:{}", "b".repeat(64)));
        match failure(resolve(&disabled_container)) {
            BootstrapError::InvalidLaunchSelection => {}
            other => panic!("expected disabled container refusal, got {other:?}"),
        }

        let mut disabled_benchmark = request();
        disabled_benchmark.benchmark_pilot = true;
        disabled_benchmark.tools = Some(ServerToolsMode::Disabled);
        match failure(resolve(&disabled_benchmark)) {
            BootstrapError::InvalidLaunchSelection => {}
            other => panic!("expected disabled benchmark refusal, got {other:?}"),
        }
    }

    #[cfg(not(feature = "container"))]
    #[test]
    fn container_mode_requires_the_container_feature() {
        let mut config = request();
        config.execution = Some(ExecutionMode::Container);
        config.tools = Some(ServerToolsMode::Real);
        config.gateway_image = Some(format!("gateway@sha256:{}", "a".repeat(64)));
        config.workload_image = Some(format!("worker@sha256:{}", "b".repeat(64)));
        let result = failure(resolve(&config));
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        match result {
            BootstrapError::WindowsRealToolsRequireStrict => {}
            other => panic!("Windows rejects container execution early, got {other:?}"),
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
        match result {
            BootstrapError::ContainerFeatureDisabled => {}
            other => panic!("expected disabled container feature, got {other:?}"),
        }
    }

    #[cfg(feature = "container")]
    #[test]
    fn container_images_require_an_immutable_sha256_digest() {
        let mut config = request();
        config.execution = Some(ExecutionMode::Container);
        config.tools = Some(ServerToolsMode::Real);
        config.gateway_image = Some("gateway:latest".to_owned());
        config.workload_image = Some(format!("worker@sha256:{}", "b".repeat(64)));
        match failure(resolve(&config)) {
            BootstrapError::ContainerImageDigest => {}
            other => panic!("expected an image digest failure, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn opening_the_same_session_store_respects_platform_writer_scope() {
        let fixture = Fixture::new("store");
        let mut config = request();
        config.session_store = Some(fixture.path("store").display().to_string());
        let resolved = resolve(&config).unwrap();
        let first = open_session_store(&resolved).unwrap();
        assert!(first.is_some());
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(
            open_session_store(&resolved)
                .unwrap()
                .unwrap()
                .handle
                .indexed()
        );
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        match open_session_store(&resolved) {
            Err(BootstrapError::SessionStoreUnavailable { detail }) => {
                assert_eq!(detail, "session store already has a writer");
            }
            Ok(_) => panic!("the same store must not open twice"),
            Err(other) => panic!("expected a locked store, got {other:?}"),
        }
        assert!(first.is_some());
    }
}
