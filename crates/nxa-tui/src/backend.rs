//! In-process backend boundary for the interactive TUI.
//!
//! Slots hold a [`BackendSession`] rather than a runtime or store handle.
//! The in-process implementation below is the production composition today;
//! a later stdio implementation can serve the same surface over pipes while
//! the frontend, event merger and quit reconciliation stay unchanged.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nxa_bootstrap::delegation;
use nxa_config::UserConfig;
use nxa_core::{
    AgentError, Command, CommandResponse, ErrorCategory, GetSnapshotCommand, ModelInstructions,
    ModelRequest, ProviderCapabilities, ProviderContext, ProviderEvent, ProviderPort,
    RetryGuidance, RunEvent, RunId, SessionId, Snapshot, SubmitCommand, ToolRegistration,
};
#[cfg(any(test, feature = "demo"))]
use nxa_fakes::{FakeProvider, FakeTool};
use nxa_openai::OpenAiProvider;
#[cfg(any(test, feature = "demo"))]
use nxa_runtime::Policy;
use nxa_runtime::transport::{CONTROL_CAPACITY, DATA_CAPACITY, EventStreams, is_control_payload};
use nxa_runtime::{Runtime, RuntimeConfig, SessionStoreHandle};
use nxa_tools::skills::SkillId;
use nxa_wire::{
    ConfigSnapshot, Op, ReadyInfo, Reply, StdioClient, decode_command_response, decode_snapshot,
};
use tokio::sync::mpsc;

use crate::{ExecutionMode, SessionConfig, SharedUserConfig};

/// Provider selection for one slot, shared by its frontend and its
/// runtime. Cloned into the provider at slot creation and refreshed on
/// every model switch, so cycling models applies to the next run without
/// a restart. The credential itself is never stored here: it is resolved
/// from the document's adjacent credentials file (or its environment
/// reference) when the run first needs it.
#[derive(Debug, Clone)]
pub(crate) struct LiveSelection {
    pub(crate) config: UserConfig,
    /// Path the document was loaded from; its directory holds the stored
    /// credentials file. `None` means no path-based configuration exists.
    pub(crate) config_path: Option<std::path::PathBuf>,
    pub(crate) provider_settings: nxa_config::settings::ProviderSettings,
    pub(crate) active_model: Option<String>,
    /// Scripted demo explicitly requested. The resolver serves fakes only
    /// through this flag; an unconfigured selection without it fails
    /// instead of silently demoing.
    pub(crate) demo: bool,
    /// Selection captured immediately before submit and consumed by the
    /// provider when this accepted run first invokes it.
    pub(crate) pending_run: Option<Box<LiveSelection>>,
    pub(crate) pending_run_id: Option<RunId>,
}

/// Shared handle between a slot's [`RunSelection`] and its provider.
pub(crate) type LiveHandle = Arc<Mutex<LiveSelection>>;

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

/// Frontend-facing wrapper over the shared provider selection. It exposes
/// only the operations the presentation layer performs; the mutex and the
/// runtime stay private to this module.
#[derive(Clone)]
pub(crate) struct RunSelection {
    binding: LiveHandle,
}

impl RunSelection {
    pub(crate) fn from_handle(binding: LiveHandle) -> Self {
        Self { binding }
    }

    #[cfg(any(test, feature = "demo"))]
    fn demo() -> Self {
        Self::from_handle(Arc::new(Mutex::new(LiveSelection {
            config: UserConfig::default_config(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: None,
            demo: true,
            pending_run: None,
            pending_run_id: None,
        })))
    }

    /// Mirrors the current document and selection into the runtime's shared
    /// selection, so the next run resolves what the header shows.
    pub(crate) fn sync(&self, config: UserConfig, active_model: Option<String>, demo: bool) {
        let mut binding = self.binding.lock().expect("live selection lockable");
        let pending_run = binding.pending_run.take();
        let pending_run_id = binding.pending_run_id.take();
        let provider_settings = binding.provider_settings.clone();
        let config_path = binding.config_path.clone();
        *binding = LiveSelection {
            config,
            config_path,
            provider_settings,
            active_model,
            demo,
            pending_run,
            pending_run_id,
        };
    }

    /// Freezes the current provider/model choice before dispatch. The
    /// provider consumes this snapshot on its first call for the run.
    pub(crate) fn prepare_run(&self) -> bool {
        let mut binding = self.binding.lock().expect("live selection lockable");
        // A pending snapshot belongs to a previously accepted run whose
        // provider has not made its first call yet. A Busy submission
        // must never replace that run's execution identity.
        if binding.pending_run.is_some() {
            return false;
        }
        let mut snapshot = binding.clone();
        snapshot.pending_run = None;
        snapshot.pending_run_id = None;
        binding.pending_run = Some(Box::new(snapshot));
        binding.pending_run_id = None;
        true
    }

    pub(crate) fn clear_unaccepted(&self, owns_pending: bool) {
        if owns_pending {
            let mut binding = self.binding.lock().expect("live selection lockable");
            binding.pending_run = None;
            binding.pending_run_id = None;
        }
    }

    pub(crate) fn bind_pending(&self, run: &RunId) {
        let mut binding = self.binding.lock().expect("live selection lockable");
        if binding.pending_run.is_some() {
            binding.pending_run_id = Some(run.clone());
        }
    }

    pub(crate) fn clear_unconsumed(&self, run: &RunId) {
        let mut binding = self.binding.lock().expect("live selection lockable");
        if binding.pending_run_id.as_ref() == Some(run) {
            binding.pending_run = None;
            binding.pending_run_id = None;
        }
    }

    pub(crate) fn pending_run_id(&self) -> Option<RunId> {
        self.binding
            .lock()
            .expect("live selection lockable")
            .pending_run_id
            .clone()
    }

    /// Reads the model identity frozen by [`Self::prepare_run`] without
    /// consuming it. This is the value a stdio submit sends to the child so
    /// the run is bound to the model selected when it was accepted.
    pub(crate) fn frozen_model(&self) -> Option<String> {
        let binding = self.binding.lock().expect("live selection lockable");
        binding
            .pending_run
            .as_deref()
            .unwrap_or(&binding)
            .active_model
            .clone()
    }

    pub(crate) fn is_demo(&self) -> bool {
        self.binding.lock().expect("live selection lockable").demo
    }

    pub(crate) fn wiring_notice(
        &self,
        tools_root: Option<&std::path::Path>,
        execution: ExecutionMode,
    ) -> String {
        let selection = self.binding.lock().expect("live selection lockable");
        wiring_notice(&selection, tools_root, execution)
    }
}

/// In-process implementation of one slot's backend session: the runtime and
/// its live provider selection. Cloning shares the same runtime, which the
/// quit path uses to cancel every slot concurrently.
#[derive(Clone)]
pub(crate) struct InProcessSession {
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
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn from_runtime(runtime: Runtime) -> Self {
        Self {
            runtime,
            selection: RunSelection::demo(),
        }
    }

    pub(crate) async fn handle(&self, command: Command) -> CommandResponse {
        self.runtime.handle(command).await.0
    }

    pub(crate) async fn submit_with_skill(
        &self,
        command: SubmitCommand,
        skill: &SkillId,
        text: &str,
    ) -> CommandResponse {
        self.runtime
            .submit_with_skill(command, &skill.to_string(), text)
            .await
    }

    pub(crate) async fn get_snapshot(
        &self,
        command: GetSnapshotCommand,
    ) -> (CommandResponse, Option<Snapshot>) {
        self.runtime.get_snapshot(command).await
    }

    pub(crate) fn selection(&self) -> RunSelection {
        self.selection.clone()
    }
}

/// In-process process-level backend: it owns the optional session store and
/// the startup configuration template used to build every slot.
#[derive(Clone)]
pub(crate) struct InProcessProcess {
    store: Option<SessionStoreHandle>,
    template: SessionConfig,
}

impl InProcessProcess {
    pub(crate) fn new(template: SessionConfig, store: Option<SessionStoreHandle>) -> Self {
        Self { store, template }
    }

    pub(crate) fn template(&self) -> &SessionConfig {
        &self.template
    }

    pub(crate) fn with_template(&self, template: SessionConfig) -> Self {
        Self {
            store: self.store.clone(),
            template,
        }
    }

    pub(crate) fn has_store(&self) -> bool {
        self.store.is_some()
    }

    pub(crate) fn create_session(
        &self,
        session_config: &SessionConfig,
    ) -> io::Result<(InProcessSession, EventStreams)> {
        let (runtime, streams, binding) =
            build_live_runtime_with_store(session_config, self.store.clone())?;
        Ok((InProcessSession::new(runtime, binding), streams))
    }

    pub(crate) fn import_legacy_sessions(&self) -> Result<usize, AgentError> {
        match &self.store {
            Some(store) => store.import_legacy_sessions(),
            None => Err(missing_store_error()),
        }
    }

    pub(crate) fn delete_session(&self, session: &SessionId) -> Result<(), AgentError> {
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
pub(crate) fn application_session_store() -> io::Result<SessionStoreHandle> {
    let directory = nxa_session::default_data_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "private local session storage is unavailable on this platform",
        )
    })?;
    nxa_bootstrap::open_directory_session_store(&directory).map_err(|error| match error {
        nxa_bootstrap::BootstrapError::DirectorySessionStoreUnavailable { detail } => {
            io::Error::other(detail)
        }
        other => io::Error::other(format!("{other:?}")),
    })
}

/// One mutation table per TUI process, shared by every slot's development
/// tools so a concurrent write to the same target is rejected explicitly.
#[cfg(unix)]
pub(crate) fn tui_mutation_ownership() -> &'static nxa_tools::MutationOwnership {
    static OWNERSHIP: std::sync::OnceLock<nxa_tools::MutationOwnership> =
        std::sync::OnceLock::new();
    OWNERSHIP.get_or_init(nxa_tools::MutationOwnership::default)
}

/// Per-run resolution outcome. `Demo` (nothing selected) keeps the
/// historic scripted script; `Failed` carries a static diagnostic for a
/// selection that exists but is unusable, so a missing credential is an
/// explicit terminal error instead of a silent fake run.
pub(crate) enum LiveResolve {
    #[cfg(any(test, feature = "demo"))]
    Demo,
    Live(OpenAiProvider),
    Failed(ErrorCategory, &'static str),
}

/// Capability contract shared by the adapters currently supported by this
/// TUI. Keep it explicit rather than deriving production claims from the demo
/// provider; the test suite pins it against each concrete current adapter.
pub(crate) fn tui_provider_capabilities() -> ProviderCapabilities {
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

#[cfg(test)]
pub(crate) fn adapter_satisfies_tui_requirements(capabilities: &ProviderCapabilities) -> bool {
    nxa_bootstrap::session::adapter_satisfies_requirements(
        capabilities,
        &crate::tui_runtime_limits(),
    )
}

#[cfg(test)]
pub(crate) fn admit_adapter<A>(
    adapter: A,
    capabilities: &ProviderCapabilities,
) -> Result<A, ErrorCategory> {
    if adapter_satisfies_tui_requirements(capabilities) {
        Ok(adapter)
    } else {
        Err(ErrorCategory::UnsupportedCapability)
    }
}

pub(crate) fn live_resolve_for_session_error(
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

pub(crate) fn resolve_tui_credential(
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
pub(crate) fn resolve_live_adapter(
    selection: &LiveSelection,
    lookup: impl FnOnce(
        &UserConfig,
        &nxa_config::CredentialRef,
    ) -> Result<String, nxa_config::ConfigError>,
) -> LiveResolve {
    let Some(model_id) = selection.active_model.as_deref() else {
        #[cfg(any(test, feature = "demo"))]
        if selection.demo {
            return LiveResolve::Demo;
        }
        return LiveResolve::Failed(
            ErrorCategory::InvalidInput,
            if cfg!(feature = "demo") {
                "no model configured: add a model or relaunch with --demo for the scripted demo"
            } else {
                "no model configured: add a model"
            },
        );
    };
    let Some(entry) = selection.config.model(model_id) else {
        return LiveResolve::Failed(ErrorCategory::InvalidInput, "selected model is unknown");
    };
    let provider_id = entry.provider.clone();
    let selected = match nxa_bootstrap::session::select_provider(
        &selection.config,
        &provider_id,
        Some(model_id),
        &selection.provider_settings,
        &crate::tui_runtime_limits(),
        lookup,
    ) {
        Ok(selected) => selected,
        Err(error) => return live_resolve_for_session_error(error.kind(), error.message()),
    };
    let (adapter, _binding) = selected.into_parts();
    LiveResolve::Live(adapter)
}

/// Production resolution: the credential comes from the file beside the
/// document this slot loaded, falling back to the platform default and then
/// the environment reference. Discovery stays deferred to the run.
pub(crate) fn resolve_live_adapter_with_config(selection: &LiveSelection) -> LiveResolve {
    let config_path = selection.config_path.as_deref();
    resolve_live_adapter(selection, |config, credential| {
        resolve_tui_credential(config, config_path, credential)
    })
}

/// Terminal provider failure with a static diagnostic. A missing
/// credential is retryable after updating it and restarting; an
/// invalid selection is not.
pub(crate) fn live_failure(category: ErrorCategory, message: &'static str) -> ProviderEvent {
    let retry = match category {
        ErrorCategory::Authentication => RetryGuidance::SafeToRetry,
        _ => RetryGuidance::DoNotRetry,
    };
    ProviderEvent::Failed(
        AgentError::new(category, message, retry).expect("static safe provider message builds"),
    )
}

/// Demo-or-live provider: serves a fresh scripted demo script for every
/// run while nothing is selected, and the configured OpenAI-compatible
/// adapter once the slot's selection resolves. The shared [`FakeProvider`]
/// consumes its script queue across calls, so without a reset the second
/// task in one process would observe an exhausted script and fail
/// instantly. Resetting per run-id keeps each demo task replayable; real
/// adapters never replay.
///
/// Resolution happens per run (not per process) from the slot's shared
/// selection, so model switches apply to the next run. Environment
/// credentials are inherited at process startup; exporting in another
/// shell cannot update this process. An unusable selection (missing
/// credential, invalid endpoint) fails the run with an explicit terminal
/// error: it never falls back to a silent fake.
pub(crate) struct PerRunProvider {
    capabilities: ProviderCapabilities,
    binding: LiveHandle,
    run_bindings: RunBindings,
    discovered_context: Arc<Mutex<HashMap<String, nxa_core::ContextWindow>>>,
    pub(crate) current: Mutex<PerRunState>,
}

pub(crate) enum ActiveProvider {
    #[cfg(any(test, feature = "demo"))]
    Fake(FakeProvider),
    Live(OpenAiProvider),
    Unavailable(ErrorCategory, &'static str),
}

pub(crate) struct PerRunState {
    pub(crate) run: Option<RunId>,
    pub(crate) provider: ActiveProvider,
}

impl PerRunProvider {
    /// Demo-only wiring: the shared selection carries no models, so every
    /// run serves the scripted demo. Unit tests use this; production uses
    /// [`PerRunProvider::live`].
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn new() -> Self {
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
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn live(binding: LiveHandle) -> Self {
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

impl ProviderPort for PerRunProvider {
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
        self.run_turn(request, context, None)
    }

    fn supports_incremental_streaming(&self) -> bool {
        // The live path forwards wire deltas; demo providers may replay
        // their completed prefix, without changing authoritative validation.
        true
    }

    fn stream_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        self.run_turn(request, context, Some(sink))
    }
}

impl PerRunProvider {
    fn run_turn(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: Option<&(dyn Fn(ProviderEvent) + Send + Sync)>,
    ) -> Vec<ProviderEvent> {
        let mut current = self.current.lock().expect("demo provider lockable");
        if current.run.as_ref() != Some(request.run()) {
            current.run = Some(request.run().clone());
            let selection = take_selection_for_run(&self.binding, request.run());
            if !selection.demo && selection.active_model.is_some() {
                let mut bindings = self.run_bindings.lock().expect("run bindings lockable");
                bindings.clear();
                bindings.insert(request.run().clone(), selection.clone());
            }
            current.provider = match resolve_live_adapter_with_config(&selection) {
                #[cfg(any(test, feature = "demo"))]
                LiveResolve::Demo => ActiveProvider::Fake(FakeProvider::demo_two_turn()),
                LiveResolve::Live(adapter) => ActiveProvider::Live(adapter),
                LiveResolve::Failed(category, message) => {
                    ActiveProvider::Unavailable(category, message)
                }
            };
        }
        match &current.provider {
            #[cfg(any(test, feature = "demo"))]
            ActiveProvider::Fake(provider) => match sink {
                Some(sink) => provider.stream_with_sink(request, context, sink),
                None => provider.stream(request, context),
            },
            ActiveProvider::Live(adapter) => match sink {
                Some(sink) => adapter.stream_with_sink(request, context, sink),
                None => adapter.stream(request, context),
            },
            ActiveProvider::Unavailable(category, message) => {
                vec![live_failure(*category, message)]
            }
        }
    }
}

pub(crate) fn take_selection_for_run(binding: &LiveHandle, run: &RunId) -> LiveSelection {
    let mut binding = binding.lock().expect("live selection lockable");
    if binding
        .pending_run_id
        .as_ref()
        .is_some_and(|pending| pending != run)
    {
        binding.pending_run = None;
        binding.pending_run_id = None;
    }
    let selection = binding
        .pending_run
        .take()
        .map_or_else(|| binding.clone(), |snapshot| *snapshot);
    binding.pending_run_id = None;
    selection
}

/// Fallible demo composition used by tests and the non-terminal fallback.
#[cfg(any(test, feature = "demo"))]
pub(crate) fn build_demo_runtime(limits: nxa_core::Limits) -> io::Result<(Runtime, EventStreams)> {
    let config = RuntimeConfig {
        limits,
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let provider = Arc::new(PerRunProvider::new());
    let tools = vec![
        ToolRegistration::read(Arc::new(FakeTool::read_only())),
        ToolRegistration::mutation(Arc::new(FakeTool::mutation())),
    ];
    Runtime::try_new(config, provider, tools).map_err(io::Error::other)
}

/// Demo session used by headless fallback and tests.
#[cfg(any(test, feature = "demo"))]
pub(crate) fn demo_session(limits: nxa_core::Limits) -> io::Result<(BackendSession, EventStreams)> {
    let (runtime, streams) = build_demo_runtime(limits)?;
    Ok((BackendSession::from_runtime(runtime), streams))
}

/// Production composition over the startup configuration: the provider
/// resolves per run from the slot's selection (demo script while nothing
/// is selected, live adapter once it resolves), and file reads/writes are
/// real and jailed to the startup root (`--tools-root`, else the working
/// directory). Returns the shared selection handle alongside so the
/// frontend keeps it in sync on model switches.
///
/// A root that cannot be canonicalized or is not a directory is an
/// explicit startup error, never a silent fallback to scripted reads.
#[cfg(test)]
pub(crate) fn build_live_runtime(
    session_config: &SessionConfig,
) -> io::Result<(Runtime, EventStreams, LiveHandle)> {
    build_live_runtime_with_store(session_config, None)
}

pub(crate) fn build_live_runtime_with_store(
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
            #[cfg(any(test, feature = "demo"))]
            None if cfg!(test) || (cfg!(feature = "demo") && session_config.demo) => {
                (nxa_bootstrap::session::ToolsMode::Fakes, None)
            }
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
                let mode = if session_config.strict_tools {
                    nxa_bootstrap::session::ToolsMode::RealFiles {
                        root: canonical.clone(),
                    }
                } else {
                    nxa_bootstrap::session::ToolsMode::Development {
                        root: canonical.clone(),
                    }
                };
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
    let (user_config, config_path) = {
        let document = session_config
            .user_config
            .lock()
            .expect("user configuration lockable");
        (document.config.clone(), document.path.clone())
    };
    let binding = Arc::new(Mutex::new(LiveSelection {
        config: user_config,
        config_path,
        provider_settings: session_config.settings.provider().clone(),
        active_model: session_config.active_model.clone(),
        demo: session_config.demo,
        pending_run: None,
        pending_run_id: None,
    }));
    let run_bindings = RunBindings::default();
    let mut config = config;
    let mut tools = tools;
    let mut instructions = ModelInstructions::default();
    let controls = if let Some(root) = delegation_root
        && !session_config.demo
        && session_config.execution == ExecutionMode::Local
        && session_config.active_model.is_some()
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
    let provider = Arc::new(PerRunProvider::live_with_bindings(
        Arc::clone(&binding),
        run_bindings,
    ));
    let (runtime, streams) = match session_store {
        Some(store) => {
            Runtime::try_new_with_session_store_handle(config, provider, tools, instructions, store)
        }
        None if controls.is_some() => {
            Runtime::try_new_with_instructions(config, provider, tools, instructions)
        }
        None => Runtime::try_new(config, provider, tools),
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

/// Reports the selection without resolving credentials or claiming it is usable.
pub(crate) fn wiring_notice(
    selection: &LiveSelection,
    tools_root: Option<&std::path::Path>,
    execution: ExecutionMode,
) -> String {
    let provider = match selection.active_model.as_deref() {
        Some(model) => format!("selected model ({model}); provider validated on submission"),
        None if selection.demo => "demo script".to_owned(),
        None => "no model selected".to_owned(),
    };
    let tools = match (execution, tools_root) {
        (ExecutionMode::Container, Some(root)) => format!(
            "UNVALIDATED container tools at {} (workspace is writable; isolation is not established)",
            root.display()
        ),
        (ExecutionMode::Container, None) => {
            "UNVALIDATED container tools (workspace unavailable)".to_owned()
        }
        (ExecutionMode::Local, None) => "scripted tools".to_owned(),
        (ExecutionMode::Local, Some(root)) => format!(
            "real file tools + sandboxed exec at {} (writes/exec require approval)",
            root.display()
        ),
    };
    format!("wiring: {provider}; {tools}")
}

/// Bounded wait for one backend command.
const STDIO_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Best-effort bound for the session close sent when a slot is dropped.
const STDIO_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Why a stdio configuration operation did not apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigOpFailureKind {
    /// The child applied the change in memory but could not save it.
    SaveFailed,
    /// The child refused the request, for example for an unknown model.
    Rejected,
    /// The request never produced a usable reply.
    Transport,
}

/// Refused configuration operation with the latest safe snapshot when one
/// was available.
#[derive(Debug, Clone)]
pub(crate) struct ConfigOpFailure {
    pub(crate) kind: ConfigOpFailureKind,
    pub(crate) snapshot: Option<Box<ConfigSnapshot>>,
}

impl ConfigOpFailure {
    fn transport() -> Self {
        Self {
            kind: ConfigOpFailureKind::Transport,
            snapshot: None,
        }
    }
}

/// Child-backed configuration channel used only by `--backend stdio`.
#[derive(Clone)]
pub(crate) struct ConfigClient {
    inner: Arc<ConfigClientInner>,
}

enum ConfigClientInner {
    Stdio(Arc<StdioClient>),
    #[cfg(test)]
    Test(Arc<TestConfigClient>),
}

impl ConfigClient {
    pub(crate) fn stdio(client: Arc<StdioClient>) -> Self {
        Self {
            inner: Arc::new(ConfigClientInner::Stdio(client)),
        }
    }

    pub(crate) fn get(&self) -> Result<ConfigSnapshot, ConfigOpFailure> {
        Self::finish(self.request(Op::ConfigGet)?)
    }

    pub(crate) fn record_use(&self, model: &str) -> Result<ConfigSnapshot, ConfigOpFailure> {
        Self::finish(self.request(Op::ConfigRecordUse {
            model: model.to_owned(),
        })?)
    }

    pub(crate) fn set_show_reasoning(&self, show: bool) -> Result<ConfigSnapshot, ConfigOpFailure> {
        Self::finish(self.request(Op::ConfigSetShowReasoning { show })?)
    }

    fn request(&self, op: Op) -> Result<Reply, ConfigOpFailure> {
        match &*self.inner {
            ConfigClientInner::Stdio(client) => {
                block_on_client(client.request(op, STDIO_REQUEST_TIMEOUT))
                    .map_err(|_| ConfigOpFailure::transport())
            }
            #[cfg(test)]
            ConfigClientInner::Test(test) => Ok(test.handle(&op)),
        }
    }

    fn finish(reply: Reply) -> Result<ConfigSnapshot, ConfigOpFailure> {
        let snapshot = reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_config_snapshot(result).ok());
        if reply.reply == nxa_core::CommandReply::Accepted {
            snapshot.ok_or(ConfigOpFailure {
                kind: ConfigOpFailureKind::Rejected,
                snapshot: None,
            })
        } else {
            let kind = if reply
                .error
                .as_ref()
                .is_some_and(|error| error.code == "config-save-failed")
            {
                ConfigOpFailureKind::SaveFailed
            } else {
                ConfigOpFailureKind::Rejected
            };
            Err(ConfigOpFailure {
                kind,
                snapshot: snapshot.map(Box::new),
            })
        }
    }
}

/// Deterministic in-memory child substitute for TUI unit tests.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestConfigClient {
    calls: Mutex<Vec<String>>,
    snapshot: Mutex<Option<ConfigSnapshot>>,
    fail_save: Mutex<bool>,
}

#[cfg(test)]
impl TestConfigClient {
    pub(crate) fn new(snapshot: ConfigSnapshot) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            snapshot: Mutex::new(Some(snapshot)),
            fail_save: Mutex::new(false),
        }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .expect("test config calls lockable")
            .clone()
    }

    pub(crate) fn fail_next_save(&self) {
        *self.fail_save.lock().expect("test config failure lockable") = true;
    }

    fn handle(&self, op: &Op) -> Reply {
        let name = match op {
            Op::ConfigGet => "config.get",
            Op::ConfigRecordUse { .. } => "config.record-use",
            Op::ConfigSetShowReasoning { .. } => "config.set-show-reasoning",
            _ => "unexpected",
        };
        self.calls
            .lock()
            .expect("test config calls lockable")
            .push(name.to_owned());
        let snapshot = self
            .snapshot
            .lock()
            .expect("test config snapshot lockable")
            .clone();
        let result = snapshot.as_ref().map(nxa_wire::encode_config_snapshot);
        let fail_save =
            std::mem::take(&mut *self.fail_save.lock().expect("test config failure lockable"));
        if fail_save {
            return Reply {
                reply: nxa_core::CommandReply::Rejected,
                error: Some(nxa_wire::WireError {
                    category: nxa_core::ErrorCategory::StorageFailure,
                    code: "config-save-failed".to_owned(),
                    message: Some("configuration could not be saved".to_owned()),
                    retry: nxa_core::RetryGuidance::DoNotRetry,
                }),
                result,
            };
        }
        if matches!(op, Op::ConfigRecordUse { model } if model == "unknown") {
            return Reply {
                reply: nxa_core::CommandReply::Rejected,
                error: Some(nxa_wire::WireError {
                    category: nxa_core::ErrorCategory::InvalidInput,
                    code: "unknown-model".to_owned(),
                    message: Some("selected model is unknown".to_owned()),
                    retry: nxa_core::RetryGuidance::DoNotRetry,
                }),
                result,
            };
        }
        Reply {
            reply: nxa_core::CommandReply::Accepted,
            error: None,
            result,
        }
    }
}

#[cfg(test)]
impl ConfigClient {
    pub(crate) fn test(snapshot: ConfigSnapshot) -> (Self, Arc<TestConfigClient>) {
        let test = Arc::new(TestConfigClient::new(snapshot));
        (
            Self {
                inner: Arc::new(ConfigClientInner::Test(Arc::clone(&test))),
            },
            test,
        )
    }
}

/// Child-backed runtime diagnostics status, used only by `--backend stdio`.
#[derive(Clone)]
pub(crate) struct DiagnosticsClient {
    inner: Arc<DiagnosticsClientInner>,
}

enum DiagnosticsClientInner {
    Stdio(Arc<StdioClient>),
    #[cfg(test)]
    Test(Arc<TestDiagnosticsClient>),
}

impl DiagnosticsClient {
    fn stdio(client: Arc<StdioClient>) -> Self {
        Self {
            inner: Arc::new(DiagnosticsClientInner::Stdio(client)),
        }
    }

    async fn write_failed(&self) -> Option<bool> {
        match &*self.inner {
            DiagnosticsClientInner::Stdio(client) => {
                let reply = client
                    .request(Op::DiagnosticsStatus, STDIO_REQUEST_TIMEOUT)
                    .await
                    .ok()?;
                if reply.reply != nxa_core::CommandReply::Accepted {
                    return None;
                }
                reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("write_failed"))
                    .and_then(serde_json::Value::as_bool)
            }
            #[cfg(test)]
            DiagnosticsClientInner::Test(test) => test.next(),
        }
    }

    #[cfg(test)]
    fn test(statuses: Vec<bool>) -> Self {
        Self {
            inner: Arc::new(DiagnosticsClientInner::Test(Arc::new(
                TestDiagnosticsClient::new(statuses),
            ))),
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestDiagnosticsClient {
    statuses: Mutex<std::collections::VecDeque<bool>>,
}

#[cfg(test)]
impl TestDiagnosticsClient {
    fn new(statuses: Vec<bool>) -> Self {
        Self {
            statuses: Mutex::new(statuses.into()),
        }
    }

    fn next(&self) -> Option<bool> {
        self.statuses
            .lock()
            .expect("test diagnostics statuses lockable")
            .pop_front()
    }
}

/// Failure to produce one Skills catalog result through a stdio child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogOpFailure {
    /// The identity is not a valid source-qualified Skill ID.
    InvalidSkill,
    /// The identity is valid but the Skill is missing or unavailable.
    UnknownSkill,
    /// The child rejected the request or the transport failed.
    Unavailable,
}

/// Child-backed Skills and project-completion channel used only by
/// `--backend stdio`. The in-process TUI keeps calling the shared local
/// functions directly.
#[derive(Clone)]
pub(crate) struct CatalogClient {
    inner: Arc<CatalogClientInner>,
}

enum CatalogClientInner {
    Stdio(Arc<StdioClient>),
    #[cfg(test)]
    Test(Arc<TestCatalogClient>),
}

impl CatalogClient {
    pub(crate) fn stdio(client: Arc<StdioClient>) -> Self {
        Self {
            inner: Arc::new(CatalogClientInner::Stdio(client)),
        }
    }

    /// Fetches the child's Skill list through `skills.list`.
    pub(crate) fn skill_list(&self) -> Result<nxa_wire::SkillList, CatalogOpFailure> {
        Self::finish(self.request(Op::SkillsList)?)
    }

    /// Fetches one Skill preview through `skills.preview`.
    pub(crate) fn skill_preview(
        &self,
        skill: &str,
    ) -> Result<nxa_wire::SkillPreview, CatalogOpFailure> {
        let reply = self.request(Op::SkillsPreview {
            skill: skill.to_owned(),
        })?;
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(
                match reply.error.as_ref().map(|error| error.code.as_str()) {
                    Some("invalid-skill") => CatalogOpFailure::InvalidSkill,
                    Some("unknown-skill") => CatalogOpFailure::UnknownSkill,
                    _ => CatalogOpFailure::Unavailable,
                },
            );
        }
        reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_skill_preview(result).ok())
            .ok_or(CatalogOpFailure::Unavailable)
    }

    /// Requests one bounded `@path` completion from the child. The caller
    /// drops a reply that belongs to an older prefix.
    pub(crate) async fn complete_paths(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<nxa_wire::ProjectCompletion, CatalogOpFailure> {
        match &*self.inner {
            CatalogClientInner::Stdio(client) => {
                let reply = client
                    .request(
                        Op::ProjectComplete {
                            prefix: prefix.to_owned(),
                            limit,
                        },
                        STDIO_REQUEST_TIMEOUT,
                    )
                    .await
                    .map_err(|_| CatalogOpFailure::Unavailable)?;
                Self::finish_completion(reply)
            }
            #[cfg(test)]
            CatalogClientInner::Test(test) => Ok(test.complete(prefix, limit)),
        }
    }

    fn request(&self, op: Op) -> Result<Reply, CatalogOpFailure> {
        match &*self.inner {
            CatalogClientInner::Stdio(client) => {
                block_on_client(client.request(op, STDIO_REQUEST_TIMEOUT))
                    .map_err(|_| CatalogOpFailure::Unavailable)
            }
            #[cfg(test)]
            CatalogClientInner::Test(test) => Ok(test.handle(&op)),
        }
    }

    fn finish(reply: Reply) -> Result<nxa_wire::SkillList, CatalogOpFailure> {
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(CatalogOpFailure::Unavailable);
        }
        reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_skill_list(result).ok())
            .ok_or(CatalogOpFailure::Unavailable)
    }

    fn finish_completion(reply: Reply) -> Result<nxa_wire::ProjectCompletion, CatalogOpFailure> {
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(CatalogOpFailure::Unavailable);
        }
        reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_project_completion(result).ok())
            .ok_or(CatalogOpFailure::Unavailable)
    }
}

/// Deterministic in-memory catalog child substitute for TUI unit tests.
#[cfg(test)]
pub(crate) struct TestCatalogClient {
    calls: Mutex<Vec<String>>,
    list: Mutex<nxa_wire::SkillList>,
    preview: Mutex<Option<nxa_wire::SkillPreview>>,
    completion: Mutex<nxa_wire::ProjectCompletion>,
}

#[cfg(test)]
impl TestCatalogClient {
    pub(crate) fn new(
        list: nxa_wire::SkillList,
        preview: Option<nxa_wire::SkillPreview>,
        completion: nxa_wire::ProjectCompletion,
    ) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            list: Mutex::new(list),
            preview: Mutex::new(preview),
            completion: Mutex::new(completion),
        }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .expect("test catalog calls lockable")
            .clone()
    }

    fn complete(&self, _prefix: &str, _limit: usize) -> nxa_wire::ProjectCompletion {
        self.calls
            .lock()
            .expect("test catalog calls lockable")
            .push("project.complete".to_owned());
        self.completion
            .lock()
            .expect("test catalog completion lockable")
            .clone()
    }

    fn handle(&self, op: &Op) -> Reply {
        let name = match op {
            Op::SkillsList => "skills.list",
            Op::SkillsPreview { .. } => "skills.preview",
            Op::ProjectComplete { .. } => "project.complete",
            _ => "unexpected",
        };
        self.calls
            .lock()
            .expect("test catalog calls lockable")
            .push(name.to_owned());
        let (reply, error, result) = match op {
            Op::SkillsList => (
                nxa_core::CommandReply::Accepted,
                None,
                Some(nxa_wire::encode_skill_list(
                    &self.list.lock().expect("test catalog list lockable"),
                )),
            ),
            Op::SkillsPreview { skill } => {
                if skill == "invalid" {
                    (
                        nxa_core::CommandReply::Rejected,
                        Some(nxa_wire::WireError {
                            category: nxa_core::ErrorCategory::InvalidInput,
                            code: "invalid-skill".to_owned(),
                            message: Some("skill identity is invalid".to_owned()),
                            retry: nxa_core::RetryGuidance::DoNotRetry,
                        }),
                        None,
                    )
                } else if skill == "missing" {
                    (
                        nxa_core::CommandReply::StaleOrUnknownTarget,
                        Some(nxa_wire::WireError {
                            category: nxa_core::ErrorCategory::InvalidInput,
                            code: "unknown-skill".to_owned(),
                            message: Some("skill is unavailable".to_owned()),
                            retry: nxa_core::RetryGuidance::DoNotRetry,
                        }),
                        None,
                    )
                } else {
                    let preview = self
                        .preview
                        .lock()
                        .expect("test catalog preview lockable")
                        .clone();
                    match preview {
                        Some(preview) => (
                            nxa_core::CommandReply::Accepted,
                            None,
                            Some(nxa_wire::encode_skill_preview(&preview)),
                        ),
                        None => (nxa_core::CommandReply::StaleOrUnknownTarget, None, None),
                    }
                }
            }
            Op::ProjectComplete { .. } => (
                nxa_core::CommandReply::Accepted,
                None,
                Some(nxa_wire::encode_project_completion(
                    &self
                        .completion
                        .lock()
                        .expect("test catalog completion lockable"),
                )),
            ),
            _ => (
                nxa_core::CommandReply::Rejected,
                Some(nxa_wire::WireError {
                    category: nxa_core::ErrorCategory::UnsupportedCapability,
                    code: "unsupported".to_owned(),
                    message: None,
                    retry: nxa_core::RetryGuidance::DoNotRetry,
                }),
                None,
            ),
        };
        Reply {
            reply,
            error,
            result,
        }
    }
}

#[cfg(test)]
impl CatalogClient {
    pub(crate) fn test(
        list: nxa_wire::SkillList,
        preview: Option<nxa_wire::SkillPreview>,
        completion: nxa_wire::ProjectCompletion,
    ) -> (Self, Arc<TestCatalogClient>) {
        let test = Arc::new(TestCatalogClient::new(list, preview, completion));
        (
            Self {
                inner: Arc::new(CatalogClientInner::Test(Arc::clone(&test))),
            },
            test,
        )
    }
}

/// One slot's backend session. The in-process variant is unchanged; the
/// stdio variant forwards typed commands over the private pipe protocol.
#[derive(Clone)]
pub(crate) enum BackendSession {
    InProcess(InProcessSession),
    Stdio(StdioSession),
}

impl BackendSession {
    /// Test-only construction over an already assembled runtime.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn from_runtime(runtime: Runtime) -> Self {
        Self::InProcess(InProcessSession::from_runtime(runtime))
    }

    pub(crate) async fn handle(&self, command: Command) -> CommandResponse {
        match self {
            Self::InProcess(session) => session.handle(command).await,
            Self::Stdio(session) => session.handle(command).await,
        }
    }

    pub(crate) async fn submit_with_skill(
        &self,
        command: SubmitCommand,
        skill: &SkillId,
        text: &str,
    ) -> CommandResponse {
        match self {
            Self::InProcess(session) => session.submit_with_skill(command, skill, text).await,
            Self::Stdio(session) => session.submit_with_skill(command, skill).await,
        }
    }

    pub(crate) async fn get_snapshot(
        &self,
        command: GetSnapshotCommand,
    ) -> (CommandResponse, Option<Snapshot>) {
        match self {
            Self::InProcess(session) => session.get_snapshot(command).await,
            Self::Stdio(session) => session.get_snapshot(command).await,
        }
    }

    pub(crate) fn selection(&self) -> RunSelection {
        match self {
            Self::InProcess(session) => session.selection(),
            Self::Stdio(session) => session.selection.clone(),
        }
    }

    /// Best-effort close when a slot is dropped. In-process sessions drop
    /// their runtime; a stdio child is told to release the live session.
    pub(crate) fn close(&self) {
        if let Self::Stdio(session) = self {
            session.close();
        }
    }

    /// Returns a static backend notice once, for the frontend transcript.
    pub(crate) fn take_backend_notice(&self) -> Option<String> {
        match self {
            Self::InProcess(_) => None,
            Self::Stdio(session) => session
                .notice
                .lock()
                .expect("backend notice lockable")
                .take(),
        }
    }

    /// Queries a child's shared diagnostics sink and reports a write failure
    /// at most once per process. The in-process backend keeps its existing
    /// local `DiagnosticLog` failure check.
    pub(crate) async fn report_diagnostics_failure(&self) -> bool {
        match self {
            Self::InProcess(_) => false,
            Self::Stdio(session) => session.report_diagnostics_failure().await,
        }
    }
}

/// Process-level backend selector. The default variant is the unchanged
/// in-process composition; the stdio variant owns one child for the whole TUI
/// process.
#[derive(Clone)]
pub(crate) enum InProcessBackend {
    InProcess(InProcessProcess),
    Stdio(StdioProcess),
}

/// New children report `ready.workspace`; older ones cannot restore a
/// session into its saved identity.
pub(crate) fn ready_supports_restore(ready: &ReadyInfo) -> bool {
    ready.workspace.is_some()
}

impl InProcessBackend {
    pub(crate) fn new(template: SessionConfig, store: Option<SessionStoreHandle>) -> Self {
        Self::InProcess(InProcessProcess::new(template, store))
    }

    pub(crate) fn stdio(
        client: Arc<StdioClient>,
        ready: ReadyInfo,
        template: SessionConfig,
    ) -> Self {
        Self::Stdio(StdioProcess {
            client,
            ready: Arc::new(ready),
            template,
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(crate) fn template(&self) -> &SessionConfig {
        match self {
            Self::InProcess(process) => process.template(),
            Self::Stdio(process) => &process.template,
        }
    }

    pub(crate) fn with_template(&self, template: SessionConfig) -> Self {
        match self {
            Self::InProcess(process) => Self::InProcess(process.with_template(template)),
            Self::Stdio(process) => Self::Stdio(StdioProcess {
                client: Arc::clone(&process.client),
                ready: Arc::clone(&process.ready),
                template,
                diagnostics_reported: Arc::clone(&process.diagnostics_reported),
            }),
        }
    }

    pub(crate) fn has_store(&self) -> bool {
        match self {
            Self::InProcess(process) => process.has_store(),
            Self::Stdio(process) => process.ready.supports("history"),
        }
    }

    pub(crate) fn is_stdio(&self) -> bool {
        matches!(self, Self::Stdio(_))
    }

    /// True when the stdio child advertises per-run model selection.
    pub(crate) fn supports_submit_model(&self) -> bool {
        match self {
            Self::InProcess(_) => false,
            Self::Stdio(process) => process.ready.supports("submit-model"),
        }
    }

    /// Child-backed Skills catalog, when the child advertises
    /// `skills-catalog`. Older children keep the local lookup behavior.
    pub(crate) fn skills_catalog_client(&self) -> Option<CatalogClient> {
        match self {
            Self::InProcess(_) => None,
            Self::Stdio(process) if process.ready.supports("skills-catalog") => {
                Some(CatalogClient::stdio(Arc::clone(&process.client)))
            }
            Self::Stdio(_) => None,
        }
    }

    /// Child-backed project completion, when the child advertises
    /// `project-complete`. Older children keep the local lookup behavior.
    pub(crate) fn project_complete_client(&self) -> Option<CatalogClient> {
        match self {
            Self::InProcess(_) => None,
            Self::Stdio(process) if process.ready.supports("project-complete") => {
                Some(CatalogClient::stdio(Arc::clone(&process.client)))
            }
            Self::Stdio(_) => None,
        }
    }

    /// Child-owned configuration channel, when the child advertises it. The
    /// in-process backend and older children keep the local document path.
    pub(crate) fn config_client(&self) -> Option<ConfigClient> {
        match self {
            Self::InProcess(_) => None,
            Self::Stdio(process) if process.ready.supports("config") => {
                Some(ConfigClient::stdio(Arc::clone(&process.client)))
            }
            Self::Stdio(_) => None,
        }
    }

    /// Workspace binding reported by the child. `None` for the in-process
    /// backend and for older children that omit `ready.workspace`.
    pub(crate) fn reported_workspace_root(&self) -> Option<Option<String>> {
        match self {
            Self::InProcess(_) => None,
            Self::Stdio(process) => process
                .ready
                .workspace
                .as_ref()
                .map(|workspace| workspace.root.clone()),
        }
    }

    /// True when restore can create a live session through this backend.
    /// Older children without `ready.workspace` keep the unavailable notice.
    pub(crate) fn supports_stdio_restore(&self) -> bool {
        match self {
            Self::InProcess(_) => true,
            Self::Stdio(process) => ready_supports_restore(&process.ready),
        }
    }

    /// Restores one saved session through the child. The child creates a live
    /// session with the saved identity and returns its bounded history.
    pub(crate) async fn restore_stdio_session(
        &self,
        target: &SessionId,
        session_config: &SessionConfig,
    ) -> io::Result<(BackendSession, EventStreams, SessionId, CommandResponse)> {
        match self {
            Self::InProcess(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "in-process restore uses its own runtime",
            )),
            Self::Stdio(process) => process.restore_session(target, session_config).await,
        }
    }

    /// Whether the legacy session file is present beside the history
    /// directory. In-process uses its local data directory; a stdio child
    /// answers `history.status` when it advertises `history`.
    pub(crate) async fn legacy_history_present_async(&self) -> Result<bool, AgentError> {
        match self {
            Self::InProcess(_) => Ok(nxa_session::default_data_dir()
                .is_some_and(|directory| directory.join("session-store.json").exists())),
            Self::Stdio(process) if process.ready.supports("history") => {
                let reply = process
                    .client
                    .request(Op::HistoryStatus, STDIO_REQUEST_TIMEOUT)
                    .await
                    .map_err(|error| client_agent_error(&error))?;
                if reply.reply != nxa_core::CommandReply::Accepted {
                    return Err(history_backend_error());
                }
                reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("legacy_present"))
                    .and_then(serde_json::Value::as_bool)
                    .ok_or_else(history_backend_error)
            }
            Self::Stdio(_) => Err(history_backend_error()),
        }
    }

    pub(crate) fn create_session(
        &self,
        session_config: &SessionConfig,
    ) -> io::Result<(BackendSession, EventStreams)> {
        match self {
            Self::InProcess(process) => {
                let (session, streams) = process.create_session(session_config)?;
                Ok((BackendSession::InProcess(session), streams))
            }
            Self::Stdio(process) => {
                let (session, streams) = process.create_session(session_config)?;
                Ok((BackendSession::Stdio(session), streams))
            }
        }
    }

    pub(crate) fn import_legacy_sessions(&self) -> Result<usize, AgentError> {
        match self {
            Self::InProcess(process) => process.import_legacy_sessions(),
            Self::Stdio(process) => {
                let reply = block_on_client(
                    process
                        .client
                        .request(Op::HistoryImport, STDIO_REQUEST_TIMEOUT),
                )
                .map_err(|error| client_agent_error(&error))?;
                reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("imported"))
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|count| usize::try_from(count).ok())
                    .ok_or_else(history_backend_error)
            }
        }
    }

    pub(crate) fn delete_session(&self, session: &SessionId) -> Result<(), AgentError> {
        match self {
            Self::InProcess(process) => process.delete_session(session),
            Self::Stdio(process) => {
                let reply = block_on_client(process.client.request(
                    Op::HistoryDelete {
                        target: session.clone(),
                    },
                    STDIO_REQUEST_TIMEOUT,
                ))
                .map_err(|error| client_agent_error(&error))?;
                accepted_or_history_error(&reply)
            }
        }
    }

    pub(crate) async fn import_legacy_sessions_async(&self) -> Result<usize, AgentError> {
        match self {
            Self::InProcess(process) => process.import_legacy_sessions(),
            Self::Stdio(process) => {
                let reply = process
                    .client
                    .request(Op::HistoryImport, STDIO_REQUEST_TIMEOUT)
                    .await
                    .map_err(|error| client_agent_error(&error))?;
                reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("imported"))
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|count| usize::try_from(count).ok())
                    .ok_or_else(history_backend_error)
            }
        }
    }

    pub(crate) async fn delete_session_async(&self, session: &SessionId) -> Result<(), AgentError> {
        match self {
            Self::InProcess(process) => process.delete_session(session),
            Self::Stdio(process) => {
                let reply = process
                    .client
                    .request(
                        Op::HistoryDelete {
                            target: session.clone(),
                        },
                        STDIO_REQUEST_TIMEOUT,
                    )
                    .await
                    .map_err(|error| client_agent_error(&error))?;
                accepted_or_history_error(&reply)
            }
        }
    }

    /// Closes the child after quit reconciliation. In-process backends do
    /// nothing (their runtime handles are dropped with the slots).
    pub(crate) fn shutdown(self, timeout: Duration) {
        if let Self::Stdio(process) = self {
            let _ = process.client.shutdown_shared(timeout);
        }
    }
}

#[derive(Clone)]
pub(crate) struct StdioProcess {
    client: Arc<StdioClient>,
    ready: Arc<ReadyInfo>,
    template: SessionConfig,
    /// One child per process: report a shared sink failure at most once.
    diagnostics_reported: Arc<AtomicBool>,
}

const HELPERS_UNAVAILABLE_NOTICE: &str =
    "Helpers are unavailable in stdio mode; container execution is not supported";

/// Whether this session asks the child for Helpers under the same conditions
/// as the in-process path: a local project root, a selected model, no demo,
/// and a child that advertises the capability.
pub(crate) fn helpers_requested(ready: &ReadyInfo, session_config: &SessionConfig) -> bool {
    ready.supports("helpers")
        && !session_config.demo
        && session_config.execution == ExecutionMode::Local
        && session_config.active_model.is_some()
        && session_config.tools_root.is_some()
}

/// The existing Helpers notice when the child did not enable them or does not
/// advertise the capability at all.
pub(crate) fn helpers_notice(
    ready: &ReadyInfo,
    result: Option<&serde_json::Value>,
) -> Option<String> {
    let enabled = result
        .and_then(|result| result.get("helpers"))
        .and_then(serde_json::Value::as_bool);
    if ready.supports("helpers") && enabled == Some(true) {
        None
    } else {
        Some(HELPERS_UNAVAILABLE_NOTICE.to_owned())
    }
}

impl StdioProcess {
    fn create_session(
        &self,
        session_config: &SessionConfig,
    ) -> io::Result<(StdioSession, EventStreams)> {
        let reply = block_on_client(self.client.request(
            Op::SessionCreate {
                model: session_config.active_model.clone(),
                project_root: None,
                helpers: helpers_requested(&self.ready, session_config),
            },
            STDIO_REQUEST_TIMEOUT,
        ))
        .map_err(client_io_error)?;
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(io::Error::other("stdio backend rejected session creation"));
        }
        let session = reply
            .result
            .as_ref()
            .and_then(|result| result.get("session"))
            .and_then(serde_json::Value::as_str)
            .and_then(|raw| SessionId::new(raw).ok())
            .ok_or_else(|| io::Error::other("stdio backend returned an invalid session"))?;
        let notice = helpers_notice(&self.ready, reply.result.as_ref());
        self.session_handle(session, session_config, notice)
    }

    async fn restore_session(
        &self,
        target: &SessionId,
        session_config: &SessionConfig,
    ) -> io::Result<(BackendSession, EventStreams, SessionId, CommandResponse)> {
        let reply = self
            .client
            .request(
                Op::HistoryRestore {
                    target: target.clone(),
                },
                STDIO_REQUEST_TIMEOUT,
            )
            .await
            .map_err(client_io_error)?;
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(io::Error::other("stdio backend rejected session restore"));
        }
        let result = reply
            .result
            .as_ref()
            .ok_or_else(|| io::Error::other("stdio backend returned no restore result"))?;
        let (adopted, response) = decode_restore_result(result)
            .ok_or_else(|| io::Error::other("stdio backend returned invalid restored history"))?;
        let (session, streams) = self.session_handle(adopted.clone(), session_config, None)?;
        Ok((BackendSession::Stdio(session), streams, adopted, response))
    }

    fn session_handle(
        &self,
        session: SessionId,
        session_config: &SessionConfig,
        initial_notice: Option<String>,
    ) -> io::Result<(StdioSession, EventStreams)> {
        let receiver = self.client.register_session(session.clone());
        let (data, data_rx) = mpsc::channel(DATA_CAPACITY);
        let (control, control_rx) = mpsc::channel(CONTROL_CAPACITY);
        let notice = Arc::new(Mutex::new(initial_notice));
        let forward_notice = Arc::clone(&notice);
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| io::Error::other("stdio backend requires an active Tokio runtime"))?;
        handle.spawn(forward_events(receiver, data, control, forward_notice));
        let selection = selection_from_config(session_config);
        Ok((
            StdioSession {
                client: Some(Arc::clone(&self.client)),
                session,
                selection,
                notice,
                submit_model: self.ready.supports("submit-model"),
                diagnostics: session_config.diagnostics.clone(),
                diagnostics_status: self
                    .ready
                    .supports("diagnostics")
                    .then(|| DiagnosticsClient::stdio(Arc::clone(&self.client))),
                diagnostics_reported: Arc::clone(&self.diagnostics_reported),
                #[cfg(test)]
                close_recorder: None,
            },
            EventStreams {
                data: data_rx,
                control: control_rx,
            },
        ))
    }
}

#[derive(Clone)]
pub(crate) struct StdioSession {
    /// `None` only in unit tests that exercise close-on-drop without a child.
    client: Option<Arc<StdioClient>>,
    session: SessionId,
    selection: RunSelection,
    notice: Arc<Mutex<Option<String>>>,
    /// True when the child accepts a per-run `submit.model` field.
    submit_model: bool,
    diagnostics: Option<crate::diagnostics::DiagnosticLog>,
    /// Child-backed `diagnostics.status`, when advertised.
    diagnostics_status: Option<DiagnosticsClient>,
    /// Shared with the process so one sink failure is reported once.
    diagnostics_reported: Arc<AtomicBool>,
    #[cfg(test)]
    close_recorder: Option<Arc<Mutex<Vec<SessionId>>>>,
}

impl StdioSession {
    fn client(&self) -> &StdioClient {
        self.client
            .as_deref()
            .expect("live stdio session has a client")
    }

    async fn handle(&self, command: Command) -> CommandResponse {
        let request = command.request().clone();
        let operation = match command {
            Command::Submit(command) => Op::Submit {
                command,
                skill: None,
                model: frozen_submit_model(&self.selection, self.submit_model),
            },
            Command::Cancel(command) => Op::Cancel(command),
            Command::Approve(command) => Op::Approve(command),
            Command::ApproveSessionDirectory(command) => Op::ApproveSessionDirectory(command),
            Command::Deny(command) => Op::Deny(command),
            Command::GetSnapshot(command) => Op::Snapshot(command),
            Command::ListSessions(command) => Op::HistoryList {
                command,
                cursor: None,
            },
            Command::RestoreSession(command) => Op::HistoryRestore {
                target: command.session,
            },
        };
        match self
            .client()
            .request(operation, STDIO_REQUEST_TIMEOUT)
            .await
        {
            Ok(reply) => reply_to_response(request, reply),
            Err(error) => error_response(request, &error),
        }
    }

    async fn submit_with_skill(&self, command: SubmitCommand, skill: &SkillId) -> CommandResponse {
        let request = command.request.clone();
        match self
            .client()
            .request(
                Op::Submit {
                    command,
                    skill: Some(skill.to_string()),
                    model: frozen_submit_model(&self.selection, self.submit_model),
                },
                STDIO_REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(reply) => reply_to_response(request, reply),
            Err(error) => error_response(request, &error),
        }
    }

    async fn get_snapshot(
        &self,
        command: GetSnapshotCommand,
    ) -> (CommandResponse, Option<Snapshot>) {
        let request = command.request.clone();
        match self
            .client()
            .request(Op::Snapshot(command), STDIO_REQUEST_TIMEOUT)
            .await
        {
            Ok(reply) => {
                let snapshot = reply
                    .result
                    .as_ref()
                    .and_then(|result| decode_snapshot(result).ok());
                (reply_to_response(request, reply), snapshot)
            }
            Err(error) => (error_response(request, &error), None),
        }
    }

    /// Best-effort release when a slot is dropped. A failed close is written
    /// to the diagnostics sink and never becomes a run failure.
    fn close(&self) {
        #[cfg(test)]
        if let Some(recorder) = &self.close_recorder {
            recorder
                .lock()
                .expect("close recorder lockable")
                .push(self.session.clone());
            return;
        }
        let Some(client) = self.client.as_deref() else {
            return;
        };
        let reply = block_on_client(client.request(
            Op::SessionClose {
                session: self.session.clone(),
            },
            STDIO_CLOSE_TIMEOUT,
        ));
        let failure = match reply {
            Ok(reply) if reply.reply == nxa_core::CommandReply::Accepted => return,
            Ok(reply) => format!("close was not accepted ({:?})", reply.reply),
            Err(error) => error.to_string(),
        };
        self.log_close_failure(&failure);
    }

    fn log_close_failure(&self, failure: &str) {
        if let Some(diagnostics) = &self.diagnostics {
            let mut log = diagnostics.clone();
            let _ = writeln!(
                log,
                "nxa-tui: stdio session.close failed for {}: {failure}",
                self.session.as_str()
            );
        }
    }

    async fn report_diagnostics_failure(&self) -> bool {
        let Some(diagnostics) = &self.diagnostics_status else {
            return false;
        };
        if diagnostics.write_failed().await != Some(true) {
            return false;
        }
        !self.diagnostics_reported.swap(true, Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn for_close_test(session: SessionId, recorder: Arc<Mutex<Vec<SessionId>>>) -> Self {
        Self {
            client: None,
            session,
            selection: RunSelection::demo(),
            notice: Arc::new(Mutex::new(None)),
            submit_model: false,
            diagnostics: None,
            diagnostics_status: None,
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
            close_recorder: Some(recorder),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_diagnostics_test(statuses: Vec<bool>) -> Self {
        Self {
            client: None,
            session: SessionId::new("sess-diagnostics").expect("test session id is valid"),
            selection: RunSelection::demo(),
            notice: Arc::new(Mutex::new(None)),
            submit_model: false,
            diagnostics: None,
            diagnostics_status: Some(DiagnosticsClient::test(statuses)),
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
            close_recorder: None,
        }
    }
}

/// Decodes the `{session, restored}` result of a new-child `history.restore`.
/// `restored` is the in-process restore reply encoding, so both transports
/// build the transcript through the same decoder.
pub(crate) fn decode_restore_result(
    result: &serde_json::Value,
) -> Option<(SessionId, CommandResponse)> {
    let session = result
        .get("session")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| SessionId::new(raw).ok())?;
    let response = decode_command_response(result.get("restored")?).ok()?;
    Some((session, response))
}

fn reply_to_response(request: nxa_core::RequestId, reply: Reply) -> CommandResponse {
    if let Some(result) = &reply.result
        && let Some(restored) = result.get("restored")
        && let Ok(decoded) = decode_command_response(restored)
    {
        return decoded;
    }
    if let Some(result) = &reply.result
        && result.get("request").is_some()
        && result.get("reply").is_some()
        && let Ok(decoded) = decode_command_response(result)
    {
        return decoded;
    }
    let run = reply
        .result
        .as_ref()
        .and_then(|result| result.get("run"))
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| RunId::new(raw).ok());
    let mut response = CommandResponse::new(request, reply.reply, run);
    if let Some(model) = reply
        .result
        .as_ref()
        .and_then(|result| result.get("model"))
        .and_then(serde_json::Value::as_str)
    {
        response = response.with_run_model(model.to_owned());
    }
    if let Some(error) = &reply.error
        && let Ok(agent) = error.to_agent_error()
    {
        response = response.with_error(agent);
    }
    response
}

fn error_response(request: nxa_core::RequestId, error: &nxa_wire::ClientError) -> CommandResponse {
    CommandResponse::new(request, nxa_core::CommandReply::Rejected, None)
        .with_error(client_agent_error(error))
}

fn client_agent_error(error: &nxa_wire::ClientError) -> AgentError {
    let (category, message) = match error {
        nxa_wire::ClientError::UnsupportedVersion { .. } => (
            ErrorCategory::UnsupportedCapability,
            "stdio backend does not support this operation",
        ),
        nxa_wire::ClientError::StartupFailed { .. } => {
            (ErrorCategory::Internal, "stdio backend startup failed")
        }
        nxa_wire::ClientError::Protocol(_) => {
            (ErrorCategory::Protocol, "stdio backend protocol error")
        }
        nxa_wire::ClientError::Exited { .. } | nxa_wire::ClientError::BackendExited => (
            ErrorCategory::UncertainOutcome,
            "backend exited; outcome unknown",
        ),
        nxa_wire::ClientError::Timeout => (ErrorCategory::Timeout, "stdio backend timed out"),
        nxa_wire::ClientError::Io(_) => (ErrorCategory::Internal, "stdio backend I/O failed"),
    };
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static stdio error message builds")
}

fn client_io_error(error: nxa_wire::ClientError) -> io::Error {
    io::Error::other(error.to_string())
}

fn history_backend_error() -> AgentError {
    AgentError::new(
        ErrorCategory::StorageFailure,
        "history operation failed",
        RetryGuidance::DoNotRetry,
    )
    .expect("static history error message builds")
}

fn accepted_or_history_error(reply: &Reply) -> Result<(), AgentError> {
    if reply.reply == nxa_core::CommandReply::Accepted {
        Ok(())
    } else {
        Err(history_backend_error())
    }
}

/// The model a stdio submit carries: the selection frozen before dispatch,
/// but only when the child advertises `submit-model`. Older children keep
/// their bind-at-create behavior and receive no per-run field.
pub(crate) fn frozen_submit_model(selection: &RunSelection, supported: bool) -> Option<String> {
    if supported {
        selection.frozen_model()
    } else {
        None
    }
}

fn selection_from_config(session_config: &SessionConfig) -> RunSelection {
    let (user_config, config_path) = {
        let document = session_config
            .user_config
            .lock()
            .expect("user configuration lockable");
        (document.config.clone(), document.path.clone())
    };
    RunSelection::from_handle(Arc::new(Mutex::new(LiveSelection {
        config: user_config,
        config_path,
        provider_settings: session_config.settings.provider().clone(),
        active_model: session_config.active_model.clone(),
        demo: session_config.demo,
        pending_run: None,
        pending_run_id: None,
    })))
}

/// Runs a client future on a private runtime. Used only where the existing
/// synchronous TUI boundary requires a blocking call.
fn block_on_client<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .expect("private stdio runtime builds");
                runtime.block_on(future)
            })
            .join()
            .expect("private stdio runtime thread joins")
    })
}

/// Event channel selected for one session event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventChannel {
    Control,
    Data,
}

/// Routes one decoded event to the control or data stream using the runtime's
/// authoritative classification, so EventMerger and reconciliation are reused.
pub(crate) fn event_channel(event: &RunEvent) -> EventChannel {
    if is_control_payload(event.payload()) {
        EventChannel::Control
    } else {
        EventChannel::Data
    }
}

async fn forward_events(
    mut receiver: mpsc::Receiver<RunEvent>,
    data: mpsc::Sender<RunEvent>,
    control: mpsc::Sender<RunEvent>,
    notice: Arc<Mutex<Option<String>>>,
) {
    while let Some(event) = receiver.recv().await {
        let sender = match event_channel(&event) {
            EventChannel::Control => &control,
            EventChannel::Data => &data,
        };
        if sender.send(event).await.is_err() {
            break;
        }
    }
    *notice.lock().expect("backend notice lockable") =
        Some("backend exited; outcome unknown".to_owned());
}
