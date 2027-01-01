//! Per-session provider and built-in tool assembly shared by transport frontends.
//!
//! The functions here take already-validated user configuration plus
//! host-owned parameters. They never lock global state, print, register
//! transport-specific plugins, or read the process environment for
//! credentials; the credential lookup is supplied by the caller.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nxa_config::{
    ConfigError, CredentialRef, ModelEntry, ProviderProfile, ProviderSettings, ToolsSettings,
    UserConfig,
};
use nxa_core::{
    CommandResponse, ContextManagementSettings, Limits, ModelInstructions, ProviderCapabilities,
    ProviderPort, ReasoningEffort, RequestId, RestoreSessionCommand, SessionId, ToolRegistration,
    ToolSpec,
};
use nxa_openai::OpenAiProvider;
use nxa_runtime::{EventStreams, Policy, Runtime, RuntimeConfig, SessionStoreHandle};

/// Tool wiring for runtime sessions. `RealFiles` executes jailed `host_read`, `host_list`,
/// `host_search`, `host_write`, `host_patch`, and sandboxed `host_exec` tools (strict mutations and exec require approval); the root is
/// validated up front and per session. On Windows, `RealFiles` only
/// registers project-local `host_read` and `host_list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolsMode {
    /// No workspace tools or project roots. The default.
    Disabled,
    /// Real jailed reads and approval-gated writes rooted here.
    RealFiles {
        /// Canonical jail root.
        root: std::path::PathBuf,
    },
    /// Development file/exec tools with session-scoped external grants.
    Development { root: std::path::PathBuf },
    #[cfg(unix)]
    Unrestricted { root: std::path::PathBuf },
    /// Explicitly selected container tools bound to this workspace and the
    /// operator-supplied immutable images. Available only with the `container`
    /// feature; this mode remains distinct from local `Development` tools.
    #[cfg(feature = "container")]
    Container {
        root: std::path::PathBuf,
        gateway_image: String,
        workload_image: String,
    },
}

/// Coarse failure class a transport maps to its own status or exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionBuildErrorKind {
    /// The request or configuration names an invalid selection.
    InvalidRequest,
    /// The request conflicts with current state.
    Conflict,
    /// A required external dependency is not ready.
    Unavailable,
    /// The selected provider credential cannot be resolved.
    CredentialUnavailable,
    /// The selected adapter does not satisfy the runtime requirements.
    UnsupportedCapability,
    /// Host assembly failed.
    Internal,
}

/// Typed session-assembly failure carrying a static diagnostic and an
/// optional non-secret detail for the caller to report.
#[derive(Debug)]
pub struct SessionBuildError {
    kind: SessionBuildErrorKind,
    message: &'static str,
    detail: Option<String>,
}

impl SessionBuildError {
    fn new(kind: SessionBuildErrorKind, message: &'static str) -> Self {
        Self {
            kind,
            message,
            detail: None,
        }
    }

    #[cfg(all(unix, feature = "container"))]
    fn with_detail(mut self, detail: String) -> Self {
        self.detail = Some(detail);
        self
    }

    /// Returns the failure class.
    #[must_use]
    pub fn kind(&self) -> SessionBuildErrorKind {
        self.kind
    }

    /// Returns the static diagnostic.
    #[must_use]
    pub fn message(&self) -> &'static str {
        self.message
    }

    /// Returns the host-side detail when one exists. It never contains
    /// credentials or provider output.
    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }
}

fn invalid(message: &'static str) -> SessionBuildError {
    SessionBuildError::new(SessionBuildErrorKind::InvalidRequest, message)
}

#[allow(dead_code)] // Used by the native Windows and unavailable-platform branches.
fn conflict(message: &'static str) -> SessionBuildError {
    SessionBuildError::new(SessionBuildErrorKind::Conflict, message)
}

#[allow(dead_code)] // Used by the container branch when that feature is enabled.
fn unavailable(message: &'static str) -> SessionBuildError {
    SessionBuildError::new(SessionBuildErrorKind::Unavailable, message)
}

fn credential_unavailable(message: &'static str) -> SessionBuildError {
    SessionBuildError::new(SessionBuildErrorKind::CredentialUnavailable, message)
}

fn internal(message: &'static str) -> SessionBuildError {
    SessionBuildError::new(SessionBuildErrorKind::Internal, message)
}

/// Host-owned inputs for [`session_tools`]. The transport supplies its own
/// mutation table, Windows command backend, and desktop-launcher selection.
pub struct SessionToolsRequest<'a> {
    pub mode: &'a ToolsMode,
    pub project_root: Option<&'a Path>,
    pub settings: &'a ToolsSettings,
    #[cfg(unix)]
    pub mutation_ownership: Option<&'a nxa_tools::MutationOwnership>,
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    pub windows_beta: Option<&'a std::sync::Arc<nxa_tools::windows_exec::WindowsBetaExec>>,
    pub desktop_launcher: bool,
}

/// Built-in tools, policy, and effective local workspace for one session.
pub struct SessionAssembly {
    pub policy: Policy,
    pub tools: Vec<ToolRegistration>,
    pub workspace: Option<PathBuf>,
}

/// Host-composed Helper controls and instructions registered into a runtime.
pub struct HelperRegistration {
    pub tools: [ToolRegistration; 2],
    pub note: &'static str,
    pub edit_schema: Option<ToolSpec>,
}

impl SessionAssembly {
    /// Replace the development executor in place, preserving registration order.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub fn install_commands(
        &mut self,
        owner: &nxa_tools::SessionTasks,
    ) -> Result<(), SessionBuildError> {
        if !self.policy.is_development() {
            return Err(conflict("session commands require development tools"));
        }
        let [exec, control] = owner.tools();
        let port = self
            .tools
            .iter_mut()
            .find(|tool| tool.port().describe().id().name() == "host_exec")
            .ok_or_else(|| unavailable("local executor unavailable"))?;
        *port = exec;
        self.tools.push(control);
        self.policy.enable_session_commands();
        Ok(())
    }

    /// Builds the policy and built-in registrations for one session root.
    /// A project override must come from the transport's authorized catalog.
    pub fn prepare(request: SessionToolsRequest<'_>) -> Result<Self, SessionBuildError> {
        Self::prepare_with_allocation(
            request,
            #[cfg(all(unix, feature = "container"))]
            None,
        )
    }

    /// Supplies a backend-owned container manager only when the operator
    /// opted into reuse on Unix.
    pub fn prepare_with_allocation(
        request: SessionToolsRequest<'_>,
        #[cfg(all(unix, feature = "container"))] managed: Option<(
            &nxa_container::ContainerManager,
            nxa_container::ContainerAllocation,
        )>,
    ) -> Result<Self, SessionBuildError> {
        Self::prepare_with_launch_options(
            request,
            #[cfg(unix)]
            None,
            #[cfg(all(unix, feature = "container"))]
            managed,
        )
    }

    /// Exclude the server's bearer variable from native children without
    /// changing the process environment or forwarding the credential itself.
    pub fn prepare_with_launch_options(
        request: SessionToolsRequest<'_>,
        #[cfg(unix)] auth_token_env: Option<&str>,
        #[cfg(all(unix, feature = "container"))] managed: Option<(
            &nxa_container::ContainerManager,
            nxa_container::ContainerAllocation,
        )>,
    ) -> Result<Self, SessionBuildError> {
        match request.mode {
            ToolsMode::Disabled => {
                if request.project_root.is_some() {
                    return Err(invalid("projects are not enabled"));
                }
                Ok(Self {
                    policy: Policy::m0_test(),
                    tools: Vec::new(),
                    workspace: None,
                })
            }
            #[cfg(unix)]
            ToolsMode::Unrestricted { root } => {
                if !request.settings.network_access
                    || request.settings.permission_mode
                        != Some(nxa_config::PermissionMode::Unrestricted)
                    || !cfg!(any(target_os = "macos", target_os = "linux"))
                {
                    return Err(invalid(
                        "native execution requires explicit operator settings",
                    ));
                }
                let root = request.project_root.unwrap_or(root);
                let policy =
                    Policy::unrestricted(root).map_err(|_| invalid("invalid native workspace"))?;
                let mut tools = nxa_tools::unrestricted_file_tools_with_ownership(
                    root,
                    request.settings,
                    request.mutation_ownership.cloned(),
                )
                .map_err(|_| internal("native file tools are unavailable"))?;
                let mut executor = nxa_tools::NativeExecutor::new(root)
                    .map_err(|_| internal("native executor unavailable"))?;
                if let Some(name) = auth_token_env {
                    executor = executor.without_env(name);
                }
                tools.push(ToolRegistration::process(std::sync::Arc::new(executor)));
                Ok(Self {
                    policy,
                    tools,
                    workspace: Some(root.to_path_buf()),
                })
            }
            #[cfg(unix)]
            ToolsMode::Development { root } => {
                let root = request.project_root.unwrap_or(root);
                let policy = Policy::development(root)
                    .map_err(|_| internal("tool permissions are invalid"))?;
                let tools = nxa_tools::development_tools_with_ownership(
                    root,
                    request.settings,
                    request.mutation_ownership.cloned(),
                )
                .map_err(|_| internal("tool wiring is invalid"))?;
                Ok(Self {
                    policy,
                    tools,
                    workspace: Some(root.to_path_buf()),
                })
            }
            #[cfg(unix)]
            ToolsMode::RealFiles { root } => {
                let root = request.project_root.unwrap_or(root);
                let tools = nxa_tools::strict_tools_with_settings(root, request.settings)
                    .map_err(|_| internal("tool wiring is invalid"))?;
                Ok(Self {
                    policy: Policy::m0_test(),
                    tools,
                    workspace: Some(root.to_path_buf()),
                })
            }
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            ToolsMode::RealFiles { root } => {
                #[cfg(feature = "windows-beta")]
                if request.windows_beta.is_some() && request.project_root.is_some() {
                    return Err(conflict("Windows Beta uses only the startup project"));
                }
                let root = request.project_root.unwrap_or(root);
                let tools = nxa_tools::windows_workspace_read_tools(root, request.settings)
                    .map_err(|_| internal("Windows project read tools are unavailable"))?;
                #[cfg(feature = "windows-beta")]
                let (policy, tools) = {
                    let mut tools = tools;
                    let mut policy = Policy::m0_test();
                    if let Some(command) = request.windows_beta {
                        tools.push(
                            nxa_tools::windows_workspace_search_tool(root, request.settings)
                                .map_err(|_| internal("Windows project search is unavailable"))?,
                        );
                        tools.push(nxa_tools::windows_workspace_create_tool(root).map_err(
                            |_| internal("Windows project file creation is unavailable"),
                        )?);
                        tools.push(command.registration());
                        if request.desktop_launcher {
                            policy = Policy::windows_beta();
                        }
                    }
                    (policy, tools)
                };
                #[cfg(not(feature = "windows-beta"))]
                let policy = Policy::m0_test();
                Ok(Self {
                    policy,
                    tools,
                    workspace: Some(root.to_path_buf()),
                })
            }
            #[cfg(not(any(
                unix,
                all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
            )))]
            ToolsMode::RealFiles { root: _ } => {
                Err(conflict("tool mode is unavailable on Windows"))
            }
            #[cfg(not(unix))]
            _ => Err(conflict("tool mode is unavailable on Windows")),
            #[cfg(all(unix, feature = "container"))]
            ToolsMode::Container {
                root,
                gateway_image,
                workload_image,
            } => {
                let root = request.project_root.unwrap_or(root);
                let tools = match managed {
                    Some((manager, allocation)) => manager.tools(
                        allocation,
                        root,
                        gateway_image,
                        workload_image,
                        request.settings,
                    ),
                    None => nxa_container::tool_registrations_with_settings(
                        root,
                        gateway_image,
                        workload_image,
                        request.settings,
                    ),
                }
                .map_err(|error| {
                    // ContainerError contains fixed host-side diagnostics only,
                    // never Docker output, environment values, or credentials.
                    unavailable("container environment is unavailable")
                        .with_detail(error.to_string())
                })?;
                Ok(Self {
                    policy: Policy::container(),
                    tools,
                    workspace: None,
                })
            }
        }
    }

    /// Completes assembly with a provider, optional scoped history handle,
    /// host notes, and optional Helper controls. The host binds controls and
    /// installs diagnostics after this returns.
    pub fn build(
        mut self,
        limits: Limits,
        provider: Arc<dyn ProviderPort + Send + Sync>,
        store: Option<SessionStoreHandle>,
        image_note: &str,
        helpers: Option<HelperRegistration>,
    ) -> Result<(Runtime, EventStreams), SessionBuildError> {
        let (helper_note, edit_schema) = match helpers {
            Some(helpers) => {
                self.tools.extend(helpers.tools);
                self.policy = self.policy.with_exploration();
                (helpers.note, helpers.edit_schema)
            }
            None => ("", None),
        };
        let instructions = if image_note.is_empty() && helper_note.is_empty() {
            ModelInstructions::default()
        } else {
            ModelInstructions::new("", format!("{image_note}\n{helper_note}").trim())
                .map_err(|_| internal("session instructions are invalid"))?
        };
        let instructions = crate::instructions::with_workspace_instructions(
            self.workspace.as_deref(),
            instructions,
        );
        let config = RuntimeConfig {
            limits,
            policy: self.policy,
            has_approval_handler: true,
        };
        let (runtime, streams) = match store {
            Some(store) => Runtime::try_new_with_session_store_handle(
                config,
                provider,
                self.tools,
                instructions,
                store,
            ),
            None => Runtime::try_new_with_instructions(config, provider, self.tools, instructions),
        }
        .map_err(|_| internal("session wiring is invalid"))?;
        let runtime = match edit_schema {
            Some(spec) => runtime
                .with_helper_edit_schema(spec)
                .map_err(|_| internal("writable Helper tool wiring is invalid"))?,
            None => runtime,
        };
        Ok((runtime, streams))
    }
}

/// Builds the policy and built-in tool registrations for one session root.
/// Compatibility wrapper for callers that do not need the effective workspace.
pub fn session_tools(
    request: SessionToolsRequest<'_>,
) -> Result<(Policy, Vec<ToolRegistration>), SessionBuildError> {
    SessionAssembly::prepare(request).map(|assembly| (assembly.policy, assembly.tools))
}

/// Supplies a backend-owned manager only when the operator opted into reuse.
/// Compatibility wrapper preserving the former allocation signature.
pub fn session_tools_with_allocation(
    request: SessionToolsRequest<'_>,
    #[cfg(all(unix, feature = "container"))] managed: Option<(
        &nxa_container::ContainerManager,
        nxa_container::ContainerAllocation,
    )>,
) -> Result<(Policy, Vec<ToolRegistration>), SessionBuildError> {
    SessionAssembly::prepare_with_allocation(
        request,
        #[cfg(all(unix, feature = "container"))]
        managed,
    )
    .map(|assembly| (assembly.policy, assembly.tools))
}

/// Restores saved history into a freshly assembled runtime without inference
/// or grants. The host owns reservation, publication, and error mapping.
pub async fn restore_history(
    runtime: &Runtime,
    request: RequestId,
    session: SessionId,
) -> CommandResponse {
    runtime
        .restore_before_model_selection(RestoreSessionCommand { request, session })
        .await
}

/// Returns the stored-credential file beside the configuration file, or the
/// platform default when no configuration path is configured.
#[must_use]
pub fn credentials_path(config_path: Option<&Path>) -> Option<PathBuf> {
    config_path
        .map(|path| path.with_file_name("credentials.json"))
        .or_else(nxa_config::credentials_path)
}

/// Resolves a provider credential from the Windows managed store when one is
/// bound, otherwise from the sidecar file beside the configuration (or the
/// platform default) and finally the environment reference.
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
pub fn resolve_provider_credential(
    config: &UserConfig,
    config_path: Option<&Path>,
    windows_config: Option<&nxa_config::WindowsConfigStore>,
    credential: &CredentialRef,
) -> Result<String, ConfigError> {
    if let (Some(store), CredentialRef::Stored { provider }) = (windows_config, credential) {
        return store.resolve_stored(config, provider);
    }
    nxa_config::resolve_credential_at(credential, credentials_path(config_path).as_deref())
}

/// Resolves a provider credential from the sidecar file beside the
/// configuration (or the platform default) and finally the environment
/// reference.
#[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
pub fn resolve_provider_credential(
    config: &UserConfig,
    config_path: Option<&Path>,
    credential: &CredentialRef,
) -> Result<String, ConfigError> {
    let _ = config;
    nxa_config::resolve_credential_at(credential, credentials_path(config_path).as_deref())
}

/// Whether an adapter's declared capabilities satisfy the runtime budgets.
/// Unknown adapter limits are accepted; known limits must cover the effective
/// runtime bound after applying the conversation and tool-output ceilings.
#[must_use]
pub fn adapter_satisfies_requirements(
    capabilities: &ProviderCapabilities,
    limits: &Limits,
) -> bool {
    capabilities.text
        && capabilities.streaming
        && capabilities.tool_calls
        && capabilities.max_context_items.is_none_or(|maximum| {
            maximum as usize
                >= limits
                    .retained_context_items
                    .min(nxa_core::provider::MAX_CONVERSATION_ITEMS)
        })
        && capabilities.max_output_bytes.is_none_or(|maximum| {
            maximum as usize
                >= limits
                    .max_tool_output_bytes
                    .min(Limits::M0_TEST_TOOL_OUTPUT_BYTES)
        })
}

fn admit_capabilities(
    capabilities: &ProviderCapabilities,
    limits: &Limits,
) -> Result<(), SessionBuildError> {
    if adapter_satisfies_requirements(capabilities, limits) {
        Ok(())
    } else {
        Err(SessionBuildError::new(
            SessionBuildErrorKind::UnsupportedCapability,
            "provider capabilities do not satisfy runtime requirements",
        ))
    }
}

/// A fully admitted provider selection whose context discovery has not run
/// yet, so the caller can release its configuration lock first.
pub struct SelectedProvider {
    profile: ProviderProfile,
    entry: Option<ModelEntry>,
    context_management: ContextManagementSettings,
    adapter: OpenAiProvider,
}

/// Build a keyless session adapter without consulting user profiles, summary
/// providers, or credentials. The model ID is validated again at dispatch.
pub fn free_provider(
    model: &str,
    settings: &ProviderSettings,
    limits: &Limits,
) -> Result<OpenAiProvider, SessionBuildError> {
    let adapter = OpenAiProvider::free(model)
        .and_then(|adapter| adapter.with_operational_settings(settings))
        .map_err(|_| invalid("invalid Free model or settings"))?;
    admit_capabilities(&adapter.capabilities(), limits)?;
    Ok(adapter)
}

impl SelectedProvider {
    /// Applies context management and best-effort discovery, returning the
    /// live adapter plus the optional bound profile/model pair.
    #[must_use]
    pub fn finish(self) -> (OpenAiProvider, Option<(ProviderProfile, ModelEntry)>) {
        let (adapter, binding) = self.into_parts();
        let adapter = if adapter.supports_context_discovery() {
            adapter.discover_context_management()
        } else {
            adapter
        };
        (adapter, binding)
    }

    /// Applies context management without context discovery, returning the
    /// adapter plus the optional bound profile/model pair. Callers that defer
    /// discovery to the start of a run use this instead of [`Self::finish`].
    #[must_use]
    pub fn into_parts(self) -> (OpenAiProvider, Option<(ProviderProfile, ModelEntry)>) {
        let adapter = self
            .adapter
            .with_context_management(self.context_management);
        (adapter, self.entry.map(|entry| (self.profile, entry)))
    }
}

/// Resolves a configured provider plus an optional model override to an
/// admitted adapter without opening a socket. The supplied closure resolves
/// the credential reference before any connection is attempted.
pub fn select_provider<F>(
    config: &UserConfig,
    id: &str,
    model: Option<&str>,
    provider_settings: &ProviderSettings,
    limits: &Limits,
    mut resolve_credential: F,
) -> Result<SelectedProvider, SessionBuildError>
where
    F: FnMut(&UserConfig, &CredentialRef) -> Result<String, ConfigError>,
{
    select_provider_inner(
        config,
        id,
        model,
        provider_settings,
        limits,
        &mut resolve_credential,
    )
}

// Share provider setup across the generic wrapper's credential-callback
// monomorphizations without allocating or changing the public signature.
fn select_provider_inner(
    config: &UserConfig,
    id: &str,
    model: Option<&str>,
    provider_settings: &ProviderSettings,
    limits: &Limits,
    resolve_credential: &mut dyn FnMut(&UserConfig, &CredentialRef) -> Result<String, ConfigError>,
) -> Result<SelectedProvider, SessionBuildError> {
    let profile = config
        .provider(id)
        .ok_or_else(|| invalid("selected provider is unknown"))?
        .clone();
    let entry = match model {
        None => None,
        Some(name) => {
            let entry = config
                .model(name)
                .ok_or_else(|| invalid("selected model is unknown"))?;
            if entry.provider != id {
                return Err(invalid("selected model belongs to another provider"));
            }
            Some(entry.clone())
        }
    };
    let context_management = resolve_context_management(config, id, model)?;
    let thinking_scope = if entry
        .as_ref()
        .is_some_and(|entry| entry.task_reasoning_effort.is_some())
    {
        "model thinking override requires a direct Ollama or official DeepSeek Chat Completions endpoint; change model thinking to Default"
    } else if profile.task_reasoning_effort.is_some() {
        "provider thinking override requires a direct Ollama or official DeepSeek Chat Completions endpoint; change provider thinking to Default"
    } else {
        "global thinking override requires a direct Ollama or official DeepSeek Chat Completions endpoint; change global thinking to Default"
    };
    let mut profile = profile;
    profile.task_reasoning_effort = resolve_task_reasoning_effort(config, id, model)?;
    if !profile.enabled {
        return Err(invalid("selected provider is disabled"));
    }
    let vendor = entry
        .as_ref()
        .map_or(profile.default_model.as_str(), |entry| &entry.name);
    let credential_value = resolve_credential(config, &profile.credential)
        .map_err(|_| credential_unavailable("provider credential is unavailable"))?;
    let adapter = OpenAiProvider::from_profile(&profile, vendor)
        .map_err(|error| {
            if profile.task_reasoning_effort.is_some()
                && error.category() == nxa_core::ErrorCategory::UnsupportedCapability
            {
                invalid(thinking_scope)
            } else {
                invalid("selected provider endpoint or model configuration is invalid")
            }
        })?
        .with_operational_settings(provider_settings)
        .map_err(|_| invalid("selected provider is invalid"))?;
    if !saved_credential_transport_allowed(&profile.credential, &adapter) {
        return Err(invalid(
            "saved API keys require HTTPS or a literal loopback address",
        ));
    }
    admit_capabilities(&adapter.capabilities(), limits)?;
    let mut adapter = adapter
        .with_resolved_credential(credential_value)
        .with_summary_max_output_tokens(config.summary_max_output_tokens());
    if let Ok(Some(summary)) = config.summary_model_for()
        && summary.provider.enabled
        && let Ok(summary_credential) = resolve_credential(config, &summary.provider.credential)
        && let Ok(summary_adapter) =
            OpenAiProvider::from_profile(&summary.provider, &summary.model.name)
                .and_then(|adapter| adapter.with_operational_settings(provider_settings))
        && saved_credential_transport_allowed(&summary.provider.credential, &summary_adapter)
    {
        let summary_settings = config
            .context_management_for(&summary.model.provider, Some(&summary.model.id))
            .unwrap_or_default();
        let summary_adapter = summary_adapter
            .with_resolved_credential(summary_credential)
            .with_context_management(summary_settings);
        adapter =
            adapter.with_summary_adapter(Box::new(summary_adapter), summary.max_output_tokens);
    }
    Ok(SelectedProvider {
        profile,
        entry,
        context_management,
        adapter,
    })
}

/// Check the frozen parent binding against the host's current allowlist.
/// Return the credential reference separately so a host can release its
/// configuration lock before consulting private storage.
pub fn prepare_child_provider(
    config: &UserConfig,
    parent: Option<(&ProviderProfile, &ModelEntry)>,
    allowed_models: &[String],
    requested: Option<&str>,
    thinking: &str,
    settings: &ProviderSettings,
) -> Result<(OpenAiProvider, CredentialRef), &'static str> {
    use nxa_config::ExplorationThinking;
    let thinking = match thinking.to_ascii_lowercase().as_str() {
        "inherit" => ExplorationThinking::Inherit,
        "off" => ExplorationThinking::Off,
        "low" => ExplorationThinking::Low,
        _ => {
            return Err("invalid delegation thinking; use inherit, off, or low (or omit thinking)");
        }
    };
    let selected = config
        .exploration_model(parent, requested, allowed_models, thinking)
        .map_err(|error| error.message())?;
    let adapter = OpenAiProvider::for_exploration(&selected, settings).map_err(|error| {
        if error.category() == nxa_core::ErrorCategory::UnsupportedCapability
            && !matches!(thinking, ExplorationThinking::Inherit)
        {
            "Selected endpoint does not support explicit thinking. Omit thinking to inherit settings if acceptable."
        } else {
            "delegation model or inherited thinking is unsupported"
        }
    })?;
    Ok((adapter, selected.provider.credential))
}

/// Prepares a configured or Free provider without context discovery.
/// Authorization (for example Free's local authentication requirement),
/// credential resolution, and discovery timing remain host-owned.
pub fn prepare_provider<F>(
    config: &UserConfig,
    id: &str,
    model: Option<&str>,
    settings: &ProviderSettings,
    limits: &Limits,
    resolve_credential: F,
) -> Result<(OpenAiProvider, Option<(ProviderProfile, ModelEntry)>), SessionBuildError>
where
    F: FnMut(&UserConfig, &CredentialRef) -> Result<String, ConfigError>,
{
    if id == nxa_config::presets::FREE.id {
        return free_provider(model.unwrap_or_default(), settings, limits)
            .map(|adapter| (adapter, None));
    }
    select_provider(config, id, model, settings, limits, resolve_credential)
        .map(SelectedProvider::into_parts)
}

fn saved_credential_transport_allowed(
    credential: &CredentialRef,
    adapter: &OpenAiProvider,
) -> bool {
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        !matches!(credential, CredentialRef::Stored { .. }) || adapter.allows_saved_key()
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    {
        let _ = (credential, adapter);
        true
    }
}

fn resolve_context_management(
    config: &UserConfig,
    id: &str,
    model: Option<&str>,
) -> Result<ContextManagementSettings, SessionBuildError> {
    config
        .context_management_for(id, model)
        .map_err(|_| invalid("selected model context configuration is invalid"))
}

fn resolve_task_reasoning_effort(
    config: &UserConfig,
    id: &str,
    model: Option<&str>,
) -> Result<Option<ReasoningEffort>, SessionBuildError> {
    config
        .task_reasoning_effort_for(id, model)
        .map_err(|_| invalid("selected model thinking configuration is invalid"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_config::AdapterKind;
    use nxa_core::ContextManagementPolicy;

    fn config() -> UserConfig {
        let mut config = UserConfig::default_config();
        config
            .add_provider(
                ProviderProfile::new(
                    "gated",
                    "Gated",
                    AdapterKind::Direct,
                    Some("http://127.0.0.1:1/v1".to_owned()),
                    CredentialRef::env_var("NXA_BOOTSTRAP_UNIT_ABSENT_9F2C").expect("valid"),
                    "m",
                )
                .expect("valid provider builds"),
            )
            .expect("provider admits");
        config
            .add_model(ModelEntry::new("gated-fast", "gated", "f").expect("valid"))
            .expect("model admits");
        config
    }

    fn failure<T>(result: Result<T, SessionBuildError>) -> SessionBuildError {
        match result {
            Ok(_) => panic!("expected a session build failure"),
            Err(error) => error,
        }
    }

    fn ok_credential(_: &UserConfig, _: &CredentialRef) -> Result<String, ConfigError> {
        Ok("test-value".to_owned())
    }

    fn server_limits() -> Limits {
        nxa_config::SettingsProfile::Server.default_limits()
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    fn resolve_credential(
        config: &UserConfig,
        path: Option<&Path>,
        credential: &CredentialRef,
    ) -> Result<String, ConfigError> {
        resolve_provider_credential(config, path, credential)
    }

    #[test]
    fn unknown_provider_is_invalid_request() {
        let error = failure(select_provider(
            &config(),
            "absent",
            None,
            &ProviderSettings::default(),
            &server_limits(),
            ok_credential,
        ));
        assert_eq!(error.kind(), SessionBuildErrorKind::InvalidRequest);
        assert_eq!(error.message(), "selected provider is unknown");
    }

    #[test]
    fn disabled_provider_is_invalid_request() {
        let mut config = config();
        let mut disabled = ProviderProfile::new(
            "disabled",
            "Disabled",
            AdapterKind::Direct,
            None,
            CredentialRef::env_var("NXA_BOOTSTRAP_UNIT_ABSENT_9F2C").expect("valid"),
            "m",
        )
        .expect("valid provider builds");
        disabled.enabled = false;
        config.add_provider(disabled).expect("provider admits");
        let error = failure(select_provider(
            &config,
            "disabled",
            None,
            &ProviderSettings::default(),
            &server_limits(),
            ok_credential,
        ));
        assert_eq!(error.kind(), SessionBuildErrorKind::InvalidRequest);
        assert_eq!(error.message(), "selected provider is disabled");
    }

    #[test]
    fn model_from_another_provider_is_invalid_request() {
        let mut config = config();
        config
            .add_provider(
                ProviderProfile::new(
                    "second",
                    "Second",
                    AdapterKind::Direct,
                    None,
                    CredentialRef::env_var("NXA_BOOTSTRAP_UNIT_ABSENT_9F2C").expect("valid"),
                    "m",
                )
                .expect("valid provider builds"),
            )
            .expect("provider admits");
        config
            .add_model(ModelEntry::new("second-fast", "second", "f").expect("valid"))
            .expect("model admits");
        let error = failure(select_provider(
            &config,
            "gated",
            Some("second-fast"),
            &ProviderSettings::default(),
            &server_limits(),
            ok_credential,
        ));
        assert_eq!(error.kind(), SessionBuildErrorKind::InvalidRequest);
        assert_eq!(
            error.message(),
            "selected model belongs to another provider"
        );
    }

    #[test]
    fn model_without_a_matching_entry_is_invalid_request() {
        let error = failure(select_provider(
            &config(),
            "gated",
            Some("absent"),
            &ProviderSettings::default(),
            &server_limits(),
            ok_credential,
        ));
        assert_eq!(error.kind(), SessionBuildErrorKind::InvalidRequest);
        assert_eq!(error.message(), "selected model is unknown");
    }

    #[test]
    fn unavailable_credential_is_credential_unavailable() {
        let error = failure(select_provider(
            &config(),
            "gated",
            None,
            &ProviderSettings::default(),
            &server_limits(),
            |_, credential| nxa_config::resolve_credential_at(credential, None),
        ));
        assert_eq!(error.kind(), SessionBuildErrorKind::CredentialUnavailable);
        assert_eq!(error.message(), "provider credential is unavailable");
    }

    #[test]
    fn summary_model_routes_when_available_and_falls_back_when_unavailable() {
        let mut config = config();
        config
            .add_provider(
                ProviderProfile::new(
                    "summarizer",
                    "Summarizer",
                    AdapterKind::Direct,
                    Some("http://127.0.0.1:2/v1".to_owned()),
                    CredentialRef::env_var("SUMMARY_ONLY_KEY").expect("valid"),
                    "summary-default",
                )
                .expect("valid provider builds"),
            )
            .expect("provider admits");
        config
            .add_model(
                ModelEntry::new("summary-model", "summarizer", "summary-model-name")
                    .expect("valid"),
            )
            .expect("model admits");
        config
            .set_summary_model(Some("summary-model".to_owned()))
            .expect("summary model reference valid");
        config
            .set_summary_max_output_tokens(Some(2048))
            .expect("summary cap valid");

        let configured = select_provider(
            &config,
            "gated",
            Some("gated-fast"),
            &ProviderSettings::default(),
            &server_limits(),
            |_, credential| {
                if credential.var_name() == "SUMMARY_ONLY_KEY" {
                    Ok("summary-token".to_owned())
                } else {
                    Ok("primary-token".to_owned())
                }
            },
        )
        .expect("primary admission succeeds");
        let (adapter, _) = configured.into_parts();
        assert_eq!(adapter.summary_model(), Some("summary-model-name"));
        assert_eq!(adapter.summary_max_output_tokens(), Some(2048));

        let fallback = select_provider(
            &config,
            "gated",
            Some("gated-fast"),
            &ProviderSettings::default(),
            &server_limits(),
            |_, credential| {
                if credential.var_name() == "SUMMARY_ONLY_KEY" {
                    Err(nxa_config::ConfigError::unsupported())
                } else {
                    Ok("primary-token".to_owned())
                }
            },
        )
        .expect("primary admission still succeeds when summary is unavailable");
        let (adapter, _) = fallback.into_parts();
        assert_eq!(adapter.summary_model(), None, "falls back to session model");
        assert_eq!(
            adapter.summary_max_output_tokens(),
            Some(2048),
            "configured summary output cap remains effective on fallback"
        );
    }

    #[test]
    fn server_default_limits_admit_the_current_openai_adapter() {
        let limits = server_limits();
        let selection = select_provider(
            &config(),
            "gated",
            Some("gated-fast"),
            &ProviderSettings::default(),
            &limits,
            ok_credential,
        )
        .expect("the current adapter satisfies the server limits");
        let (adapter, binding) = selection.into_parts();
        assert!(adapter_satisfies_requirements(
            &adapter.capabilities(),
            &limits
        ));
        let binding = binding.expect("the selected model is returned as a binding");
        assert_eq!(binding.0.id, "gated");
        assert_eq!(binding.1.id, "gated-fast");

        let mut capabilities = adapter.capabilities();
        capabilities.tool_calls = false;
        assert!(!adapter_satisfies_requirements(&capabilities, &limits));
    }

    #[test]
    fn unsatisfied_capabilities_are_unsupported_capability() {
        let mut capabilities = nxa_openai::OpenAiProvider::new(
            "https://example.invalid",
            CredentialRef::env_var("NXA_BOOTSTRAP_UNIT_ABSENT_9F2C").expect("valid"),
            "m",
        )
        .expect("adapter builds")
        .capabilities();
        capabilities.tool_calls = false;
        assert!(!adapter_satisfies_requirements(
            &capabilities,
            &server_limits()
        ));
        let error = failure(admit_capabilities(&capabilities, &server_limits()));
        assert_eq!(error.kind(), SessionBuildErrorKind::UnsupportedCapability);
        assert_eq!(
            error.message(),
            "provider capabilities do not satisfy runtime requirements"
        );
    }

    #[test]
    fn credentials_path_is_beside_the_configuration_file() {
        let config_path = Path::new("settings/provider.json");
        assert_eq!(
            credentials_path(Some(config_path)),
            Some(config_path.with_file_name("credentials.json"))
        );
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    #[test]
    fn stored_credentials_resolve_beside_the_configuration_file() {
        let fixture = fixture_root("credentials");
        let config_path = fixture.join("provider.json");
        std::fs::write(
            fixture.join("credentials.json"),
            r#"{"gated":"stored-value"}"#,
        )
        .unwrap();
        let credential = CredentialRef::stored("gated").expect("valid reference");
        assert_eq!(
            resolve_credential(&config(), Some(&config_path), &credential).unwrap(),
            "stored-value"
        );
        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    #[test]
    fn missing_stored_credentials_keep_the_underlying_failure() {
        let fixture = fixture_root("credentials-missing");
        let config_path = fixture.join("provider.json");
        let credential = CredentialRef::stored("gated").expect("valid reference");
        assert!(resolve_credential(&config(), Some(&config_path), &credential).is_err());
        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn invalid_context_and_thinking_configuration_map_to_invalid_request() {
        let mut config = config();
        config
            .add_provider(
                ProviderProfile::new(
                    "second",
                    "Second",
                    AdapterKind::Direct,
                    None,
                    CredentialRef::env_var("NXA_BOOTSTRAP_UNIT_ABSENT_9F2C").expect("valid"),
                    "m",
                )
                .expect("valid provider builds"),
            )
            .expect("provider admits");
        config
            .add_model(ModelEntry::new("second-fast", "second", "f").expect("valid"))
            .expect("model admits");
        set_valid_global_context(&mut config);

        let context = failure(resolve_context_management(
            &config,
            "gated",
            Some("second-fast"),
        ));
        assert_eq!(context.kind(), SessionBuildErrorKind::InvalidRequest);
        assert_eq!(
            context.message(),
            "selected model context configuration is invalid"
        );

        let thinking = failure(resolve_task_reasoning_effort(
            &config,
            "gated",
            Some("second-fast"),
        ));
        assert_eq!(thinking.kind(), SessionBuildErrorKind::InvalidRequest);
        assert_eq!(
            thinking.message(),
            "selected model thinking configuration is invalid"
        );
    }

    fn set_valid_global_context(config: &mut UserConfig) {
        config.set_context_management(
            ContextManagementPolicy::new(65, 10, nxa_core::ContextCompactionStrategy::Summarize)
                .expect("valid context policy"),
        );
    }

    fn fixture_root(label: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "nxa-bootstrap-session-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[cfg(unix)]
    fn requests<'a>(mode: &'a ToolsMode, settings: &'a ToolsSettings) -> SessionToolsRequest<'a> {
        SessionToolsRequest {
            mode,
            project_root: None,
            settings,
            #[cfg(unix)]
            mutation_ownership: None,
            #[cfg(all(
                target_os = "windows",
                target_arch = "x86_64",
                target_env = "msvc",
                feature = "windows-beta"
            ))]
            windows_beta: None,
            desktop_launcher: false,
        }
    }

    #[test]
    fn disabled_mode_rejects_a_project_root() {
        let root = fixture_root("disabled");
        let error = failure(session_tools(SessionToolsRequest {
            mode: &ToolsMode::Disabled,
            project_root: Some(&root),
            settings: &ToolsSettings::default(),
            #[cfg(unix)]
            mutation_ownership: None,
            #[cfg(all(
                target_os = "windows",
                target_arch = "x86_64",
                target_env = "msvc",
                feature = "windows-beta"
            ))]
            windows_beta: None,
            desktop_launcher: false,
        }));
        assert_eq!(error.kind(), SessionBuildErrorKind::InvalidRequest);
        assert_eq!(error.message(), "projects are not enabled");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn disabled_mode_registers_no_tools_or_workspace() {
        let settings = ToolsSettings::default();
        let assembly = SessionAssembly::prepare(requests(&ToolsMode::Disabled, &settings))
            .ok()
            .unwrap();
        assert!(assembly.tools.is_empty());
        assert!(assembly.workspace.is_none());
        assert_eq!(assembly.policy.revision(), Policy::m0_test().revision());
    }

    #[cfg(unix)]
    #[test]
    fn development_mode_selects_the_development_policy() {
        let root = fixture_root("development");
        let mode = ToolsMode::Development { root: root.clone() };
        let settings = ToolsSettings::default();
        let (policy, tools) = session_tools(requests(&mode, &settings)).ok().unwrap();
        assert!(policy.is_development());
        assert!(!tools.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn strict_real_files_selects_the_m0_policy() {
        let root = fixture_root("strict");
        let mode = ToolsMode::RealFiles { root: root.clone() };
        let settings = ToolsSettings::default();
        let (policy, _) = session_tools(requests(&mode, &settings)).ok().unwrap();
        assert!(!policy.is_development());
        assert!(!policy.is_container());
        assert_eq!(policy.revision(), Policy::m0_test().revision());
        std::fs::remove_dir_all(root).unwrap();
    }
}
