//! In-process backend implementation for the terminal front end.
//!
//! This crate owns every concrete execution dependency: runtime, providers,
//! tools, session store, delegation, bootstrap assembly, container image
//! resolution and test-only scripted fixture fakes. The `nxa-tui` client links
//! it only through the default `in-process` feature.

#![forbid(unsafe_code)]

pub use nxa_openai::preset_models;

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

use nxa_bootstrap::delegation;
use nxa_config::UserConfig;
use nxa_core::{
    AgentError, Command, CommandResponse, ErrorCategory, GetSnapshotCommand, ModelInstructions,
    ModelRequest, ProviderCapabilities, ProviderContext, ProviderEvent, ProviderPort, RequestId,
    RetryGuidance, RunId, SessionId, SkillId, Snapshot, SubmitCommand, ToolRegistration,
};
#[cfg(any(test, feature = "testing"))]
use nxa_fakes::FakeProvider;
use nxa_frontend::{
    EventStreams, ExecutionMode, LiveHandle, LiveSelection, RunSelection, SessionConfig,
    SharedUserConfig, take_selection_for_run,
};
use nxa_openai::OpenAiProvider;
#[cfg(any(test, feature = "testing"))]
use nxa_runtime::Policy;
use nxa_runtime::RuntimeConfig;
pub use nxa_runtime::{Runtime, SessionStoreHandle};

/// Runtime limits selected by the TUI settings profile.
#[must_use]
pub fn tui_runtime_limits() -> nxa_core::Limits {
    nxa_config::SettingsProfile::Tui.default_limits()
}

/// Parent selection captured when a run first reaches its provider.
type RunBindings = Arc<Mutex<HashMap<RunId, LiveSelection>>>;

/// Resolves one child provider from the parent's captured selection.
type ChildResolver = dyn Fn(
        &LiveSelection,
        Option<&str>,
        &str,
    ) -> Result<Arc<dyn ProviderPort + Send + Sync>, &'static str>
    + Send
    + Sync;

/// TUI implementation of the shared delegation binding interface.
struct TuiChildModels {
    bindings: RunBindings,
    resolve: Arc<ChildResolver>,
}

impl delegation::ChildModels for TuiChildModels {
    fn child_provider(
        &self,
        parent: &RunId,
        requested: Option<&str>,
        thinking: &str,
    ) -> Result<Arc<dyn ProviderPort + Send + Sync>, &'static str> {
        let selection = self
            .bindings
            .lock()
            .expect("run bindings lockable")
            .get(parent)
            .cloned()
            .ok_or("delegation parent model is unavailable")?;
        (self.resolve)(&selection, requested, thinking)
    }
}

/// Production child resolution over the TUI's captured selection, using the
/// same allowed-model and credential rules as every other transport.
fn child_resolver(
    user_config: SharedUserConfig,
    allowed_models: Vec<String>,
) -> Result<Arc<ChildResolver>, AgentError> {
    let config_path = {
        let document = user_config.lock().expect("user configuration lockable");
        document.path.clone()
    };
    Ok(Arc::new(
        move |selection: &LiveSelection, requested, thinking| {
            delegation::resolve_child_provider(
                &selection.config,
                config_path.as_deref(),
                &selection.provider_settings,
                selection.active_model.as_deref(),
                &allowed_models,
                requested,
                thinking,
            )
        },
    ))
}

/// In-process implementation of one slot's backend session: the runtime and
/// its live provider selection. Cloning shares the same runtime, which the
/// quit path uses to cancel every slot concurrently.
#[derive(Clone)]
pub struct InProcessSession {
    runtime: Runtime,
    selection: RunSelection,
}

impl InProcessSession {
    fn new(runtime: Runtime, binding: LiveHandle) -> Self {
        Self {
            runtime,
            selection: RunSelection::from_handle(binding),
        }
    }

    /// Test-only construction over an already assembled runtime.
    #[cfg(any(test, feature = "testing"))]
    pub fn from_runtime(runtime: Runtime) -> Self {
        Self {
            runtime,
            selection: RunSelection::demo(),
        }
    }

    pub async fn handle(&self, command: Command) -> CommandResponse {
        if let Command::ListSessions(list) = &command
            && let Some(store) = self.runtime.session_store_handle().filter(|s| s.indexed())
        {
            let request = list.request.clone();
            let limit = list.limit;
            let result = tokio::task::spawn_blocking(move || {
                let mut cursor = None;
                let mut entries = Vec::new();
                let mut titles = HashMap::new();
                loop {
                    let page = store.list_page(cursor.as_ref(), limit)?;
                    entries.extend(page.sessions);
                    titles.extend(page.titles);
                    cursor = page.next;
                    if cursor.is_none() {
                        return Ok::<_, AgentError>((entries, titles));
                    }
                }
            })
            .await
            .unwrap_or_else(|_| Err(missing_store_error()));
            return match result {
                Ok((entries, titles)) => {
                    CommandResponse::new(request, nxa_core::CommandReply::Accepted, None)
                        .with_sessions(entries)
                        .with_session_titles(titles)
                }
                Err(e) => CommandResponse::new(request, nxa_core::CommandReply::Rejected, None)
                    .with_error(e),
            };
        }
        self.runtime.handle(command).await.0
    }

    pub async fn submit_with_skill(
        &self,
        command: SubmitCommand,
        skill: &SkillId,
        text: &str,
    ) -> CommandResponse {
        self.runtime
            .submit_with_skill(command, &skill.to_string(), text)
            .await
    }

    /// Stages bounded user text for the named active run at its next safe
    /// model boundary. The runtime only stages it; consumption is observed
    /// through the event stream's `UserSteered` event.
    pub async fn steer(
        &self,
        run: &RunId,
        request: RequestId,
        text: &str,
    ) -> Result<(), &'static str> {
        if text.is_empty() || text.len() > nxa_core::commands::MAX_INPUT_BYTES {
            return Err("steering input is invalid");
        }
        self.runtime
            .steer(run, request, text)
            .await
            .map(|_| ())
            .ok_or("the run no longer accepts steering")
    }

    pub async fn get_snapshot(
        &self,
        command: GetSnapshotCommand,
    ) -> (CommandResponse, Option<Snapshot>) {
        self.runtime.get_snapshot(command).await
    }

    pub fn selection(&self) -> RunSelection {
        self.selection.clone()
    }
}

/// In-process process-level backend: it owns the optional session store and
/// the startup configuration template used to build every slot.
#[derive(Clone)]
pub struct InProcessProcess {
    store: Option<SessionStoreHandle>,
    template: SessionConfig,
}

impl InProcessProcess {
    pub fn new(template: SessionConfig, store: Option<SessionStoreHandle>) -> Self {
        Self { store, template }
    }

    pub fn template(&self) -> &SessionConfig {
        &self.template
    }

    pub fn with_template(&self, template: SessionConfig) -> Self {
        Self {
            store: self.store.clone(),
            template,
        }
    }

    pub fn has_store(&self) -> bool {
        self.store.is_some()
    }

    pub fn create_session(
        &self,
        session_config: &SessionConfig,
    ) -> io::Result<(InProcessSession, EventStreams)> {
        let (runtime, streams, binding) =
            build_live_runtime_with_store(session_config, self.store.clone())?;
        Ok((InProcessSession::new(runtime, binding), streams))
    }

    pub fn delete_session(&self, session: &SessionId) -> Result<(), AgentError> {
        match &self.store {
            Some(store) => store.delete_session(session),
            None => Err(missing_store_error()),
        }
    }
}

fn missing_store_error() -> AgentError {
    AgentError::new(
        ErrorCategory::InvalidInput,
        "persistent session storage is unavailable",
        RetryGuidance::DoNotRetry,
    )
    .expect("static safe storage message builds")
}

/// Opens the private local session store used by the production TUI.
pub fn application_session_store() -> io::Result<SessionStoreHandle> {
    open_application_store(None, false, None).map(|(store, _)| store)
}

/// Opens an already mapped store without onboarding.
pub fn application_session_store_with_source(
    config: &SessionConfig,
    shared_store: Option<std::path::PathBuf>,
    projects_path: Option<std::path::PathBuf>,
    default_project_root: Option<std::path::PathBuf>,
) -> io::Result<SessionStoreHandle> {
    let source = nxa_session::SharedHistorySource::scoped(
        shared_store,
        config.tools_root.as_deref(),
        projects_path,
        default_project_root,
    );
    open_application_store(Some(source), false, config.tools_root.as_deref())
        .map(|(store, _)| store)
}

/// Opens the production store for an interactive TUI launch and performs
/// first-launch workspace onboarding before opening managed history. Returns
/// whether a project was added to the selected catalog.
pub fn application_session_store_with_source_and_onboarding(
    config: &SessionConfig,
    shared_store: Option<std::path::PathBuf>,
    projects_path: Option<std::path::PathBuf>,
    default_project_root: Option<std::path::PathBuf>,
) -> io::Result<(SessionStoreHandle, bool)> {
    let source = nxa_session::SharedHistorySource::scoped(
        shared_store,
        config.tools_root.as_deref(),
        projects_path,
        default_project_root,
    );
    open_application_store(Some(source), true, config.tools_root.as_deref())
}

fn open_application_store(
    source: Option<nxa_session::SharedHistorySource>,
    interactive: bool,
    workspace: Option<&std::path::Path>,
) -> io::Result<(SessionStoreHandle, bool)> {
    let opened = nxa_bootstrap::open_workspace_history(None, source, interactive, workspace)?;
    Ok((opened.handle, opened.added))
}

/// One mutation table per TUI process, shared by every slot's development
/// tools so a concurrent write to the same target is rejected explicitly.
#[cfg(unix)]
pub fn tui_mutation_ownership() -> &'static nxa_tools::MutationOwnership {
    static OWNERSHIP: std::sync::OnceLock<nxa_tools::MutationOwnership> =
        std::sync::OnceLock::new();
    OWNERSHIP.get_or_init(nxa_tools::MutationOwnership::default)
}

/// Per-run resolution outcome. `Failed` carries a static diagnostic for an
/// unusable selection, so a missing credential is an explicit terminal error
/// instead of a silent fallback.
pub enum LiveResolve {
    #[cfg(any(test, feature = "testing"))]
    Demo,
    Live(Box<OpenAiProvider>),
    Failed(ErrorCategory, &'static str),
}

/// Capability contract shared by the adapters currently supported by this
/// TUI. Keep it explicit rather than deriving production claims from the demo
/// provider; the test suite pins it against each concrete current adapter.
pub fn tui_provider_capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        text: true,
        streaming: true,
        tool_calls: true,
        structured_output: false,
        usage_reporting: true,
        max_context_items: None,
        max_output_bytes: None,
    }
}

#[cfg(any(test, feature = "testing"))]
pub fn adapter_satisfies_tui_requirements(capabilities: &ProviderCapabilities) -> bool {
    nxa_bootstrap::session::adapter_satisfies_requirements(capabilities, &tui_runtime_limits())
}

#[cfg(any(test, feature = "testing"))]
pub fn admit_adapter<A>(
    adapter: A,
    capabilities: &ProviderCapabilities,
) -> Result<A, ErrorCategory> {
    if adapter_satisfies_tui_requirements(capabilities) {
        Ok(adapter)
    } else {
        Err(ErrorCategory::UnsupportedCapability)
    }
}

pub fn live_resolve_for_session_error(
    kind: nxa_bootstrap::session::SessionBuildErrorKind,
    message: &'static str,
) -> LiveResolve {
    match kind {
        nxa_bootstrap::session::SessionBuildErrorKind::CredentialUnavailable => {
            LiveResolve::Failed(
                ErrorCategory::Authentication,
                "provider credential is unavailable",
            )
        }
        nxa_bootstrap::session::SessionBuildErrorKind::UnsupportedCapability => {
            LiveResolve::Failed(
                ErrorCategory::UnsupportedCapability,
                "provider capabilities do not satisfy TUI runtime requirements",
            )
        }
        _ => LiveResolve::Failed(ErrorCategory::InvalidInput, message),
    }
}

pub fn resolve_tui_credential(
    config: &UserConfig,
    config_path: Option<&std::path::Path>,
    credential: &nxa_config::CredentialRef,
) -> Result<String, nxa_config::ConfigError> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    return nxa_bootstrap::session::resolve_provider_credential(
        config,
        config_path,
        None,
        credential,
    );
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    nxa_bootstrap::session::resolve_provider_credential(config, config_path, credential)
}

/// Resolves the active model to a live adapter through an injected
/// credential lookup, so the missing/empty contract is testable without
/// touching the process environment. Values never enter the diagnostic.
pub fn resolve_live_adapter(
    selection: &LiveSelection,
    lookup: impl FnMut(
        &UserConfig,
        &nxa_config::CredentialRef,
    ) -> Result<String, nxa_config::ConfigError>,
) -> LiveResolve {
    let Some(model_id) = selection.active_model.as_deref() else {
        #[cfg(any(test, feature = "testing"))]
        if selection.demo {
            return LiveResolve::Demo;
        }
        return LiveResolve::Failed(
            ErrorCategory::InvalidInput,
            "no model configured: add a model",
        );
    };
    if nxa_config::presets::free_model(model_id).is_some() {
        return match nxa_bootstrap::session::free_provider(
            model_id,
            &selection.provider_settings,
            &tui_runtime_limits(),
        ) {
            Ok(adapter) => LiveResolve::Live(Box::new(adapter)),
            Err(error) => live_resolve_for_session_error(error.kind(), error.message()),
        };
    }
    let Some(entry) = selection.config.model(model_id) else {
        return LiveResolve::Failed(ErrorCategory::InvalidInput, "selected model is unknown");
    };
    let provider_id = entry.provider.clone();
    let selected = match nxa_bootstrap::session::select_provider(
        &selection.config,
        &provider_id,
        Some(model_id),
        &selection.provider_settings,
        &tui_runtime_limits(),
        lookup,
    ) {
        Ok(selected) => selected,
        Err(error) => return live_resolve_for_session_error(error.kind(), error.message()),
    };
    let (adapter, _binding) = selected.into_parts();
    LiveResolve::Live(Box::new(adapter))
}

/// Production resolution: the credential comes from the file beside the
/// document this slot loaded, falling back to the platform default and then
/// the environment reference. Discovery stays deferred to the run.
pub fn resolve_live_adapter_with_config(selection: &LiveSelection) -> LiveResolve {
    let config_path = selection.config_path.as_deref();
    resolve_live_adapter(selection, |config, credential| {
        resolve_tui_credential(config, config_path, credential)
    })
}

/// Terminal provider failure with a static diagnostic. A missing
/// credential is retryable after updating it and restarting; an
/// invalid selection is not.
pub fn live_failure(category: ErrorCategory, message: &'static str) -> ProviderEvent {
    let retry = match category {
        ErrorCategory::Authentication => RetryGuidance::SafeToRetry,
        _ => RetryGuidance::DoNotRetry,
    };
    ProviderEvent::Failed(
        AgentError::new(category, message, retry).expect("static safe provider message builds"),
    )
}

/// Per-run provider: resolves the configured OpenAI-compatible adapter from
/// the slot's shared selection, while test fixtures may serve a fresh
/// scripted response for each run. The shared `FakeProvider` consumes its
/// script queue across calls, so test runs reset per run-id; real adapters
/// never replay.
///
/// Resolution happens per run (not per process) from the slot's shared
/// selection, so model switches apply to the next run. Environment
/// credentials are inherited at process startup; exporting in another
/// shell cannot update this process. An unusable selection (missing
/// credential, invalid endpoint) fails the run with an explicit terminal
/// error: it never falls back to a simulated provider.
pub struct PerRunProvider {
    capabilities: ProviderCapabilities,
    binding: LiveHandle,
    run_bindings: RunBindings,
    discovered_context: Arc<Mutex<HashMap<String, nxa_core::ContextWindow>>>,
    pub current: Mutex<PerRunState>,
}

#[derive(Clone)]
pub enum ActiveProvider {
    #[cfg(any(test, feature = "testing"))]
    Fake(Arc<FakeProvider>),
    Live(Box<OpenAiProvider>),
    Unavailable(ErrorCategory, &'static str),
}

pub struct PerRunState {
    pub run: Option<RunId>,
    pub provider: ActiveProvider,
}

impl PerRunProvider {
    /// Test-only wiring: the shared selection carries no models, so every run
    /// serves the scripted fixture. Production uses `live_with_bindings`.
    #[cfg(any(test, feature = "testing"))]
    pub fn new() -> Self {
        Self::live(Arc::new(Mutex::new(LiveSelection {
            config: UserConfig::default_config(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: None,
            demo: true,
            pending_run: None,
            pending_run_id: None,
        })))
    }

    /// Production wiring over the slot's shared selection.
    #[cfg(any(test, feature = "testing"))]
    pub fn live(binding: LiveHandle) -> Self {
        Self::live_with_bindings(binding, RunBindings::default())
    }

    /// Production wiring that also records each run's captured selection for
    /// delegation tools.
    fn live_with_bindings(binding: LiveHandle, run_bindings: RunBindings) -> Self {
        Self {
            capabilities: tui_provider_capabilities(),
            binding,
            run_bindings,
            discovered_context: Arc::new(Mutex::new(HashMap::new())),
            current: Mutex::new(PerRunState {
                run: None,
                provider: ActiveProvider::Unavailable(
                    ErrorCategory::InvalidInput,
                    "no run selected",
                ),
            }),
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl Default for PerRunProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ProviderPort for PerRunProvider {
    fn can_reduce_reasoning(&self, run: &RunId) -> bool {
        let current = self.current.lock().expect("live provider lockable");
        current.run.as_ref() == Some(run)
            && matches!(&current.provider, ActiveProvider::Live(adapter) if adapter.can_reduce_reasoning(run))
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    fn context_management(&self) -> nxa_core::ContextManagementSettings {
        self.context_management_for_run().0
    }

    fn context_management_for_run(
        &self,
    ) -> (
        nxa_core::ContextManagementSettings,
        Option<nxa_core::ContextWindowDiscovery>,
    ) {
        let selection_info = {
            let binding = self.binding.lock().expect("live selection lockable");
            let selection = binding.pending_run.as_deref().unwrap_or(&binding);
            let Some(model_id) = selection.active_model.as_deref() else {
                return (nxa_core::ContextManagementSettings::default(), None);
            };
            let Some(entry) = selection.config.model(model_id) else {
                return (nxa_core::ContextManagementSettings::default(), None);
            };
            // Invalid selections fail explicitly when resolving the live adapter;
            // no window or policy is inferred for an unavailable model.
            let settings = selection
                .config
                .context_management_for(&entry.provider, Some(model_id))
                .unwrap_or_default();
            let Some(profile) = selection.config.provider(&entry.provider) else {
                return (settings, None);
            };
            if !profile.enabled {
                return (settings, None);
            }
            let mut profile = profile.clone();
            profile.task_reasoning_effort = match selection
                .config
                .task_reasoning_effort_for(&entry.provider, Some(model_id))
            {
                Ok(effort) => effort,
                Err(_) => return (settings, None),
            };
            (
                settings,
                format!(
                    "{:?}",
                    (
                        &entry.provider,
                        &entry.id,
                        &entry.name,
                        &profile.endpoint,
                        profile.protocol
                    )
                ),
                profile,
                entry.name.clone(),
                selection.provider_settings.clone(),
            )
        };
        let (mut settings, cache_key, profile, model_name, provider_settings) = selection_info;
        if settings.window.is_some() {
            return (settings, None);
        }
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
        let cache = self.discovered_context.clone();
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
        // The live path forwards wire deltas; test fixtures may replay their
        // completed prefix, without changing authoritative validation.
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

    fn summary_max_output_tokens_for_run(&self, _run: &RunId) -> Option<u32> {
        let binding = self.binding.lock().expect("live selection lockable");
        let selection = binding.pending_run.as_deref().unwrap_or(&binding);
        selection.config.summary_max_output_tokens()
    }

    fn reasoning_replay_policy(&self) -> nxa_core::ReasoningReplayPolicy {
        let selection = self.current_selection();
        match resolve_live_adapter_with_config(&selection) {
            LiveResolve::Live(adapter) => adapter.reasoning_replay_policy(),
            _ => nxa_core::ReasoningReplayPolicy::Required,
        }
    }

    fn summary_context_management_for_run(
        &self,
        _run: &RunId,
    ) -> Option<nxa_core::ContextManagementSettings> {
        let selection = self.current_selection();
        match resolve_live_adapter_with_config(&selection) {
            LiveResolve::Live(adapter) => adapter.summary_context_management(),
            _ => None,
        }
    }
}

impl PerRunProvider {
    fn current_selection(&self) -> LiveSelection {
        let binding = self.binding.lock().expect("live selection lockable");
        binding.pending_run.as_deref().unwrap_or(&binding).clone()
    }

    fn run_turn(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: Option<&(dyn Fn(ProviderEvent) + Send + Sync)>,
        summary: bool,
    ) -> Vec<ProviderEvent> {
        let provider = {
            let mut current = self.current.lock().expect("per-run provider lockable");
            if current.run.as_ref() != Some(request.run()) {
                current.run = Some(request.run().clone());
                let selection = take_selection_for_run(&self.binding, request.run());
                let live = selection.active_model.is_some();
                #[cfg(any(test, feature = "testing"))]
                let live = live && !selection.demo;
                if live {
                    let mut bindings = self.run_bindings.lock().expect("run bindings lockable");
                    bindings.clear();
                    bindings.insert(request.run().clone(), selection.clone());
                }
                current.provider = match resolve_live_adapter_with_config(&selection) {
                    #[cfg(any(test, feature = "testing"))]
                    LiveResolve::Demo => {
                        ActiveProvider::Fake(Arc::new(FakeProvider::demo_two_turn()))
                    }
                    LiveResolve::Live(adapter) => ActiveProvider::Live(adapter),
                    LiveResolve::Failed(category, message) => {
                        ActiveProvider::Unavailable(category, message)
                    }
                };
            }
            current.provider.clone()
        };
        match provider {
            #[cfg(any(test, feature = "testing"))]
            ActiveProvider::Fake(provider) => match (summary, sink) {
                (true, Some(sink)) => provider.stream_summary_with_sink(request, context, sink),
                (true, None) => provider.stream_summary(request, context),
                (false, Some(sink)) => provider.stream_with_sink(request, context, sink),
                (false, None) => provider.stream(request, context),
            },
            ActiveProvider::Live(adapter) => match (summary, sink) {
                (true, Some(sink)) => adapter.stream_summary_with_sink(request, context, sink),
                (true, None) => adapter.stream_summary(request, context),
                (false, Some(sink)) => adapter.stream_with_sink(request, context, sink),
                (false, None) => adapter.stream(request, context),
            },
            ActiveProvider::Unavailable(category, message) => {
                vec![live_failure(category, message)]
            }
        }
    }
}

/// Fallible offline composition for tests.
#[cfg(any(test, feature = "testing"))]
pub fn build_demo_runtime(limits: nxa_core::Limits) -> io::Result<(Runtime, EventStreams)> {
    let config = RuntimeConfig {
        limits,
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let provider = Arc::new(PerRunProvider::new());
    let tools = nxa_fakes::session_tools();
    Runtime::try_new(config, provider, tools).map_err(io::Error::other)
}

/// Offline session for tests.
#[cfg(any(test, feature = "testing"))]
pub fn demo_session(limits: nxa_core::Limits) -> io::Result<(InProcessSession, EventStreams)> {
    let (runtime, streams) = build_demo_runtime(limits)?;
    Ok((InProcessSession::from_runtime(runtime), streams))
}

fn local_tools_mode(
    session_config: &SessionConfig,
    canonical: std::path::PathBuf,
) -> io::Result<nxa_bootstrap::session::ToolsMode> {
    use nxa_bootstrap::session::ToolsMode;
    use nxa_config::PermissionMode;

    let permission = session_config.settings.permission_mode();
    if session_config.strict_tools || permission == Some(PermissionMode::Strict) {
        return Ok(ToolsMode::RealFiles { root: canonical });
    }
    if permission == Some(PermissionMode::Unrestricted) {
        #[cfg(unix)]
        {
            return Ok(ToolsMode::Unrestricted { root: canonical });
        }
        #[cfg(not(unix))]
        {
            let _ = canonical;
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unrestricted local tools are unavailable on this platform",
            ));
        }
    }
    Ok(ToolsMode::Development { root: canonical })
}

/// Production composition over the startup configuration: the provider
/// resolves per run from the slot's selection, and file reads/writes are
/// real and jailed to the startup root (`--tools-root`, else the working
/// directory). Returns the shared selection handle alongside so the
/// frontend keeps it in sync on model switches.
///
/// A root that cannot be canonicalized or is not a directory is an
/// explicit startup error, never a silent fallback to scripted reads.
#[cfg(any(test, feature = "testing"))]
pub fn build_live_runtime(
    session_config: &SessionConfig,
) -> io::Result<(Runtime, EventStreams, LiveHandle)> {
    build_live_runtime_with_store(session_config, None)
}

pub fn build_live_runtime_with_store(
    session_config: &SessionConfig,
    session_store: Option<SessionStoreHandle>,
) -> io::Result<(Runtime, EventStreams, LiveHandle)> {
    let (mode, delegation_root) = match session_config.execution {
        ExecutionMode::Container => {
            #[cfg(feature = "container")]
            {
                if session_config.tools_root.is_none() || session_config.strict_tools {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "container execution requires a workspace and development policy",
                    ));
                }
                let root = session_config.tools_root.as_deref().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "container workspace is missing",
                    )
                })?;
                let gateway_image = session_config.gateway_image.as_deref().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "gateway image is missing")
                })?;
                let workload_image = session_config.workload_image.as_deref().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "workload image is missing")
                })?;
                (
                    nxa_bootstrap::session::ToolsMode::Container {
                        root: root.to_owned(),
                        gateway_image: gateway_image.to_owned(),
                        workload_image: workload_image.to_owned(),
                    },
                    None,
                )
            }
            #[cfg(not(feature = "container"))]
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "container execution is not enabled in this build",
                ));
            }
        }
        ExecutionMode::Local => match &session_config.tools_root {
            #[cfg(any(test, feature = "testing"))]
            None => (nxa_bootstrap::session::ToolsMode::Disabled, None),
            #[cfg(not(any(test, feature = "testing")))]
            None => return Err(io::Error::other("workspace root is unavailable")),
            Some(root) => {
                let canonical = std::fs::canonicalize(root).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "tools root is unusable")
                })?;
                if !canonical.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "tools root is unusable",
                    ));
                }
                let mode = local_tools_mode(session_config, canonical.clone())?;
                (mode, Some(canonical))
            }
        },
    };
    let (policy, tools) =
        nxa_bootstrap::session::session_tools(nxa_bootstrap::session::SessionToolsRequest {
            mode: &mode,
            project_root: None,
            settings: session_config.settings.tools(),
            #[cfg(unix)]
            mutation_ownership: Some(tui_mutation_ownership()),
            desktop_launcher: false,
        })
        .map_err(|error| match error.detail() {
            Some(detail) => io::Error::other(detail),
            None => io::Error::other(error.message()),
        })?;
    #[cfg(any(test, feature = "testing"))]
    let tools = if matches!(mode, nxa_bootstrap::session::ToolsMode::Disabled) {
        nxa_fakes::session_tools()
    } else {
        tools
    };
    let config = RuntimeConfig {
        limits: session_config.settings.limits(),
        policy,
        has_approval_handler: true,
    };
    runtime_with_tools(
        session_config,
        config,
        tools,
        session_store,
        delegation_root.as_deref(),
    )
}

fn runtime_with_tools(
    session_config: &SessionConfig,
    config: RuntimeConfig,
    tools: Vec<ToolRegistration>,
    session_store: Option<SessionStoreHandle>,
    delegation_root: Option<&std::path::Path>,
) -> io::Result<(Runtime, EventStreams, LiveHandle)> {
    let binding = Arc::new(Mutex::new(LiveSelection::from_session(session_config)));
    let run_bindings = RunBindings::default();
    let mut config = config;
    let mut tools = tools;
    let mut instructions = ModelInstructions::default();
    let allow_controls =
        session_config.execution == ExecutionMode::Local && session_config.active_model.is_some();
    #[cfg(any(test, feature = "testing"))]
    let allow_controls = allow_controls && !session_config.demo;
    let controls = if let Some(root) = delegation_root
        && allow_controls
        && let Ok(handle) = tokio::runtime::Handle::try_current()
    {
        let reads = nxa_tools::project_read_tools(root, session_config.settings.tools())
            .map_err(io::Error::other)?;
        let resolve = child_resolver(
            Arc::clone(&session_config.user_config),
            session_config.settings.server().exploration_models.clone(),
        )
        .map_err(io::Error::other)?;
        let models: Arc<dyn delegation::ChildModels> = Arc::new(TuiChildModels {
            bindings: Arc::clone(&run_bindings),
            resolve,
        });
        let controls = delegation::Controls::new(handle, models, reads);
        tools.extend(controls.registrations());
        config.policy = config.policy.with_exploration();
        instructions =
            ModelInstructions::new("", delegation::DELEGATION_NOTE).map_err(io::Error::other)?;
        Some(controls)
    } else {
        None
    };
    let instructions =
        nxa_bootstrap::instructions::with_workspace_instructions(delegation_root, instructions);
    let provider = Arc::new(PerRunProvider::live_with_bindings(
        Arc::clone(&binding),
        run_bindings,
    ));
    let (runtime, streams) = match session_store {
        Some(store) => {
            Runtime::try_new_with_session_store_handle(config, provider, tools, instructions, store)
        }
        None => Runtime::try_new_with_instructions(config, provider, tools, instructions),
    }
    .map_err(io::Error::other)?;
    if let Some(controls) = controls {
        controls.bind(&runtime);
    }
    runtime.enable_local_reasoning();
    let runtime = match &session_config.diagnostics {
        Some(log) => runtime.with_diagnostic_writer(log.clone()),
        None => runtime,
    };
    Ok((runtime, streams, binding))
}

/// Returns the local Skills dialog content for a user Skill list or preview.
#[cfg(unix)]
pub fn local_skill_document(
    config_path: Option<&std::path::Path>,
    id: Option<&str>,
) -> Result<(String, String), &'static str> {
    use nxa_tools::skills::{SkillCatalog, SkillPreviewError};

    let catalog = SkillCatalog::for_user_config(config_path);
    if let Some(id) = id {
        let preview = catalog.preview(id).map_err(|error| match error {
            SkillPreviewError::InvalidId => "Usage: :skills [user:<name>]",
            SkillPreviewError::Unavailable => "This local user Skill could not be read.",
        })?;
        return Ok((preview.title, preview.text));
    }
    let entries = catalog
        .entries()
        .map_err(|_| "Could not read the local Skills directory.")?;
    Ok((
        "Skills".to_owned(),
        nxa_frontend::skill_list_text(
            entries
                .iter()
                .map(|entry| (entry.id.as_str(), entry.description.as_str())),
        ),
    ))
}

/// Local user Skills are unavailable outside Unix.
#[cfg(not(unix))]
pub fn local_skill_document(
    _config_path: Option<&std::path::Path>,
    _id: Option<&str>,
) -> Result<(String, String), &'static str> {
    Err("Local Skills are unavailable on this platform.")
}

/// Loads one selected user Skill body from the local catalog.
#[cfg(unix)]
pub fn load_skill_body(config_path: Option<&std::path::Path>, id: &SkillId) -> io::Result<String> {
    nxa_tools::skills::SkillCatalog::for_user_config(config_path).load(id)
}

/// Local user Skill bodies are unavailable outside Unix.
#[cfg(not(unix))]
pub fn load_skill_body(
    _config_path: Option<&std::path::Path>,
    _id: &SkillId,
) -> io::Result<String> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Local Skills are unavailable on this platform.",
    ))
}

/// Bounded path completion beneath the canonical project root.
#[must_use]
pub fn find_project_paths(root: &std::path::Path, query: &str) -> Vec<String> {
    nxa_tools::project_complete::complete_project_paths(
        root,
        query,
        nxa_tools::project_complete::MAX_RESULTS,
    )
    .paths
}

/// Resolves configured container image references to immutable local IDs.
#[cfg(all(unix, feature = "container"))]
pub fn resolve_container_images(session_config: &mut SessionConfig) -> io::Result<()> {
    if let Some(root) = session_config.tools_root.as_deref() {
        nxa_bootstrap::validate_backend_location(root).map_err(io::Error::other)?;
    }
    let resolve = |image: Option<String>, label: &str| -> io::Result<String> {
        let image = image.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("container mode requires {label} image; set it in user config or pass its image flag"),
            )
        })?;
        nxa_bootstrap::resolve_local_image(&image).map_err(|error| {
            io::Error::other(format!(
                "{label} image resolution failed: {error}; check Docker on PATH, the local default context, daemon availability, and the installed image reference (no image was pulled)"
            ))
        })
    };
    session_config.gateway_image = Some(resolve(session_config.gateway_image.clone(), "gateway")?);
    session_config.workload_image =
        Some(resolve(session_config.workload_image.clone(), "workload")?);
    Ok(())
}

/// Container images are unavailable outside Unix.
#[cfg(all(not(unix), feature = "container"))]
pub fn resolve_container_images(_session_config: &mut SessionConfig) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "container execution is not enabled on this platform",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    use nxa_config::projects::{ProjectCatalog, path_near_config};
    use nxa_core::store::StoredMessage;
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };
    use nxa_frontend::shared_user_config;

    use super::*;

    static NONCE: AtomicU64 = AtomicU64::new(0);

    fn private_dir(path: &Path) {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(path).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn template(workspace: &Path, config_path: &Path) -> SessionConfig {
        SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(
                UserConfig::default_config(),
                Some(config_path.to_path_buf()),
            ),
            settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .expect("test settings load"),
            active_model: None,
            tools_root: Some(workspace.to_path_buf()),
            strict_tools: false,
            execution: ExecutionMode::Local,
            gateway_image: None,
            workload_image: None,
            demo: false,
        }
    }

    #[test]
    fn local_tools_mode_uses_unrestricted_only_when_explicitly_resolved() {
        let workspace = std::path::PathBuf::from("/workspace");
        let config_path = Path::new("/tmp/nxa-tui-config.json");
        let mode = |session_config: &SessionConfig| {
            local_tools_mode(session_config, workspace.clone()).unwrap()
        };
        assert_eq!(
            mode(&template(&workspace, config_path)),
            nxa_bootstrap::session::ToolsMode::Development {
                root: workspace.clone()
            }
        );

        let mut legacy_strict = template(&workspace, config_path);
        legacy_strict.strict_tools = true;
        assert_eq!(
            mode(&legacy_strict),
            nxa_bootstrap::session::ToolsMode::RealFiles {
                root: workspace.clone()
            }
        );

        let mut explicit_strict = template(&workspace, config_path);
        explicit_strict
            .settings
            .resolve_permission_mode(Some(nxa_config::PermissionMode::Strict), false, true)
            .unwrap();
        assert_eq!(
            mode(&explicit_strict),
            nxa_bootstrap::session::ToolsMode::RealFiles {
                root: workspace.clone()
            }
        );

        let mut development = template(&workspace, config_path);
        development
            .settings
            .resolve_permission_mode(Some(nxa_config::PermissionMode::Development), false, true)
            .unwrap();
        assert_eq!(
            mode(&development),
            nxa_bootstrap::session::ToolsMode::Development {
                root: workspace.clone()
            }
        );

        let mut unrestricted = template(&workspace, config_path);
        unrestricted
            .settings
            .resolve_permission_mode(Some(nxa_config::PermissionMode::Unrestricted), false, true)
            .unwrap();
        assert_eq!(
            mode(&unrestricted),
            nxa_bootstrap::session::ToolsMode::Unrestricted {
                root: workspace.clone()
            }
        );
    }

    fn create_session(store: &mut nxa_session::AppendOnlySessionStore, id: &str) {
        let session = SessionId::new(id).unwrap();
        let checkpoint = SessionCheckpoint::new(
            session.clone(),
            STORE_FORMAT_REVISION,
            1,
            vec![StoredMessage {
                source: "user".to_owned(),
                text: "shared input".to_owned(),
                complete: true,
            }],
            "tui-local-test",
        )
        .unwrap();
        store.initialize_session(&checkpoint).unwrap();
        let run = RunId::new(format!("run-{id}")).unwrap();
        store
            .append_source_items(
                &session,
                &run,
                &[ModelContextItem::user_text("shared input").unwrap()],
            )
            .unwrap();
        store.close_session(&session);
    }

    #[tokio::test]
    async fn in_process_runtime_lists_and_restores_only_the_current_project() {
        use nxa_core::{CommandReply, ListSessionsCommand, RequestId, RestoreSessionCommand};
        let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "nxa-tui-local-shared-{}-{nonce}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        private_dir(&root);
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let workspace = std::fs::canonicalize(workspace).unwrap();
        let config_path = root.join("config.json");
        let catalog_path = path_near_config(&config_path);
        let mut catalog = ProjectCatalog::default();
        let project = catalog.add("Workspace", &workspace).unwrap();
        catalog.save(&catalog_path).unwrap();

        let shared_directory = root.join("shared");
        let writer = nxa_session::DirectorySessionStore::open_unified(&shared_directory).unwrap();
        {
            let mut shared = writer.for_project(&project.id).unwrap();
            create_session(&mut shared, "sess-shared");
        }
        {
            let mut other = writer.for_project("project-999").unwrap();
            create_session(&mut other, "sess-other");
        }
        let log_path = shared_directory
            .join("sessions")
            .join("736573732d736861726564")
            .join("events.jsonl");
        let shared_before = (
            std::fs::read(shared_directory.join("session-index.json")).unwrap(),
            std::fs::read(shared_directory.join("session-projects.json")).unwrap(),
            std::fs::read(&log_path).unwrap(),
        );
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let local_handle = {
            let source = nxa_session::SharedHistorySource::scoped(
                Some(shared_directory.clone()),
                Some(&workspace),
                Some(catalog_path.clone()),
                None,
            );
            SessionStoreHandle::new(Box::new(source.open_unified(&shared_directory).unwrap()))
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let local_handle = SessionStoreHandle::new(Box::new(
            nxa_session::DirectorySessionStore::open_unified(&shared_directory)
                .unwrap()
                .for_project(&project.id)
                .unwrap(),
        ));
        let session_config = template(&workspace, &config_path);
        let process = InProcessProcess::new(session_config.clone(), Some(local_handle.clone()));
        let (slot, streams) = process.create_session(&session_config).unwrap();
        let listed = slot
            .handle(Command::ListSessions(
                ListSessionsCommand::new(RequestId::new("req-list").unwrap(), 128).unwrap(),
            ))
            .await;
        let ids: Vec<_> = listed
            .sessions()
            .iter()
            .map(|entry| entry.session.as_str())
            .collect();
        assert_eq!(ids, vec!["sess-shared"]);
        let restore = |id: &str| {
            Command::RestoreSession(RestoreSessionCommand {
                request: RequestId::new(format!("req-{id}")).unwrap(),
                session: SessionId::new(id).unwrap(),
            })
        };
        assert_eq!(
            slot.handle(restore("sess-other")).await.reply(),
            CommandReply::Rejected
        );
        let target = SessionId::new("sess-shared").unwrap();
        assert_eq!(
            slot.handle(restore(target.as_str())).await.reply(),
            CommandReply::Accepted
        );
        let busy = local_handle
            .load_source_records(&target, 0, 10)
            .expect_err("the restored live session owns the writer lease");
        assert_eq!(busy.category(), ErrorCategory::StorageFailure);
        assert!(
            busy.message()
                .contains("session is in use by another writer"),
            "{busy:?}"
        );
        assert_eq!(
            std::fs::read(shared_directory.join("session-index.json")).unwrap(),
            shared_before.0,
            "the shared index is not modified by restore"
        );
        assert_eq!(
            std::fs::read(shared_directory.join("session-projects.json")).unwrap(),
            shared_before.1,
            "the shared project bindings are not modified by restore"
        );
        assert_eq!(
            std::fs::read(&log_path).unwrap(),
            shared_before.2,
            "the shared session log is not modified by restore"
        );
        assert_eq!(writer.list_sessions(10).unwrap().len(), 2);

        drop(slot);
        drop(streams);
        drop(process);
        assert_eq!(
            local_handle
                .load_source_records(&target, 0, 10)
                .unwrap()
                .len(),
            1
        );
        assert!(
            local_handle
                .load_session(&SessionId::new("sess-other").unwrap())
                .is_err()
        );
        drop(local_handle);
        drop(writer);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn onboarding_failure_keeps_the_safe_cause() {
        let source = nxa_session::SharedHistorySource::scoped(None, None, None, None);
        let mapped = nxa_bootstrap::open_workspace_history(
            Some(std::path::Path::new(".")),
            Some(source),
            true,
            None,
        )
        .err()
        .expect("missing workspace fails before opening");
        assert_eq!(mapped.kind(), io::ErrorKind::Other);
        assert!(
            mapped
                .to_string()
                .contains("workspace onboarding failed: workspace is unavailable"),
            "{mapped}"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn onboarding_adds_the_workspace_once_before_opening_the_store() {
        let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "nxa-tui-local-onboard-{}-{nonce}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        private_dir(&root);
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let workspace = std::fs::canonicalize(workspace).unwrap();
        let config_path = root.join("config.json");
        let catalog_path = path_near_config(&config_path);
        let shared = root.join("shared");
        let session_config = template(&workspace, &config_path);

        let (first_store, added) = application_session_store_with_source_and_onboarding(
            &session_config,
            Some(shared.clone()),
            Some(catalog_path.clone()),
            None,
        )
        .unwrap();
        assert!(added, "first launch registers the workspace");
        let catalog = ProjectCatalog::load(&catalog_path)
            .unwrap()
            .expect("catalog was written");
        assert_eq!(catalog.projects().len(), 1);
        assert_eq!(catalog.projects()[0].path, workspace);
        assert_eq!(catalog.projects()[0].name, "workspace");
        drop(first_store);

        let (second_store, added) = application_session_store_with_source_and_onboarding(
            &session_config,
            Some(shared),
            Some(catalog_path.clone()),
            None,
        )
        .unwrap();
        assert!(!added, "reopening reuses the existing mapping");
        let catalog = ProjectCatalog::load(&catalog_path)
            .unwrap()
            .expect("catalog still present");
        assert_eq!(catalog.projects().len(), 1);
        drop(second_store);
        let _ = std::fs::remove_dir_all(root);
    }
}
