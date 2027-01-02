use super::*;

pub(super) fn session_limit_reply(id: &str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::ResourceLimit,
            "session-limit",
            "session capacity is full",
            RetryGuidance::RetryAfterBackoff,
        )),
        None,
    )
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn tui_workspace_onboarding_requested() -> Result<bool, &'static str> {
    parse_tui_workspace_onboarding(
        std::env::var_os(nxa_config::TUI_WORKSPACE_ONBOARD_ENV).as_deref(),
    )
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn parse_tui_workspace_onboarding(
    value: Option<&std::ffi::OsStr>,
) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(value) if value.to_str() == Some("1") => Ok(true),
        Some(_) => Err("invalid TUI workspace onboarding intent"),
    }
}
/// Reads the TUI parent's internal shared-history environment. Direct
/// `nxa-headless --stdio` invocations carry none of these variables and keep
/// their existing local-only behavior. An unknown explicit value fails
/// startup instead of silently ignoring a parent request.
pub(super) fn tui_history_source(
    history_requested: bool,
    workspace_root: Option<&Path>,
) -> Result<Option<nxa_session::SharedHistorySource>, &'static str> {
    let Some(source) = std::env::var_os(TUI_SESSION_SOURCE_ENV) else {
        return Ok(None);
    };
    let source = source
        .to_str()
        .ok_or("invalid TUI session source environment")?;
    match nxa_config::TuiSessionSource::parse(source) {
        Some(nxa_config::TuiSessionSource::Local) => return Ok(None),
        Some(nxa_config::TuiSessionSource::Shared) => {}
        None => return Err("invalid TUI session source environment"),
    }
    if !history_requested {
        return Ok(None);
    }
    let path = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        if path(TUI_SHARED_STORE_ENV).is_some()
            || path(TUI_SHARED_PROJECTS_ENV).is_some()
            || path(TUI_SHARED_DEFAULT_PROJECT_ENV).is_some()
        {
            return Err("explicit shared session paths are unavailable on Windows");
        }
        Ok(Some(nxa_session::SharedHistorySource::scoped(
            None,
            workspace_root,
            None,
            None,
        )))
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let shared = nxa_session::SharedHistorySource::scoped(
            path(TUI_SHARED_STORE_ENV),
            workspace_root,
            path(TUI_SHARED_PROJECTS_ENV),
            path(TUI_SHARED_DEFAULT_PROJECT_ENV),
        );
        Ok(Some(shared))
    }
}
pub(super) async fn create_session(
    shared: &Arc<Shared>,
    id: &str,
    model: Option<String>,
    project_root: Option<String>,
    helpers: bool,
) -> Value {
    create_session_with(shared, id, model, project_root, helpers, false).await
}
pub(super) async fn create_session_with(
    shared: &Arc<Shared>,
    id: &str,
    model: Option<String>,
    project_root: Option<String>,
    helpers: bool,
    task_views: bool,
) -> Value {
    // Saved sessions outlive this child. A process-local counter can alias a
    // saved identity and prevent it from being restored after restart.
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return create_failure(
            id,
            CreateFailure::internal("session identity could not be generated"),
        );
    }
    let session = SessionId::new(format!("sess-stdio-{:032x}", u128::from_be_bytes(bytes)))
        .expect("random session id is valid");
    let reservation = match SessionReservation::reserve(shared) {
        Some(reservation) => reservation,
        None => return session_limit_reply(id),
    };
    // A project opened before onboarding can receive a model on a later submit.
    let tools_available = shared.tools_root.is_some();
    #[cfg(any(test, feature = "testing"))]
    let tools_available = tools_available && !shared.scripted_provider;
    let live = model.is_some() || tools_available;
    let assembled = match assemble_session(
        shared,
        session.clone(),
        live,
        project_root,
        helpers,
        task_views,
    )
    .await
    {
        Ok(assembled) => assembled,
        Err(error) if task_views && error.category == ErrorCategory::UnsupportedCapability => {
            return task_views_unavailable(id);
        }
        Err(error) => return create_failure(id, error),
    };
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    let views_enabled = assembled.commands.is_some();
    #[cfg(not(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    )))]
    let views_enabled = false;
    if task_views && !views_enabled {
        return create_failure(
            id,
            CreateFailure::internal("task views could not be enabled"),
        );
    }
    let (writable, helpers) = (assembled.writable, assembled.helpers);
    if !reservation.commit(session.clone(), model.clone(), assembled) {
        if task_views && shared.shutting_down.load(Ordering::Acquire) {
            return task_views_unavailable(id);
        }
        return already_open_reply(id);
    }
    let mut result = json!({
        "session": session.as_str(),
        "model": model,
        "writable": writable,
        "helpers": helpers,
    });
    if task_views {
        result["task_views"] = json!(true);
    }
    reply(id, CommandReply::Accepted, None, Some(result))
}
pub(super) async fn assemble_session(
    shared: &Arc<Shared>,
    session: SessionId,
    live_provider: bool,
    project_root: Option<String>,
    helpers: bool,
    task_views: bool,
) -> Result<BuiltSession, CreateFailure> {
    let plan = shared.session_plan(session, live_provider, project_root, helpers, task_views);
    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    let mut built = tokio::task::spawn_blocking(move || plan.build_with_handle(runtime_handle))
        .await
        .map_err(|_| CreateFailure::internal("session assembly failed"))??;
    if shared.local_reasoning {
        built.runtime.enable_local_reasoning();
    }
    if let Some(log) = &shared.diagnostics {
        built.runtime = built.runtime.with_diagnostic_writer(log.clone());
    }
    Ok(built)
}

impl CreatePlan {
    pub(super) fn build_with_handle(
        self,
        runtime_handle: Option<tokio::runtime::Handle>,
    ) -> Result<BuiltSession, CreateFailure> {
        let CreatePlan {
            session,
            task_views,
            shutting_down,
            tools_settings,
            #[cfg(unix)]
            mutation_ownership,
            limits,
            history,
            exploration_models,
            tools_root,
            strict_tools,
            permission_mode,
            execution,
            gateway_image: _gateway_image,
            workload_image: _workload_image,
            #[cfg(any(test, feature = "testing"))]
            scripted_provider,
            live_provider,
            project_root,
            helpers: requested_helpers,
        } = self;
        let project_root = match project_root {
            Some(requested)
                if history.is_some()
                    || (cfg!(all(
                        target_os = "windows",
                        target_arch = "x86_64",
                        target_env = "msvc"
                    )) && tools_root.is_some()) =>
            {
                #[cfg(unix)]
                let effective = tools_root
                    .clone()
                    .ok_or_else(|| CreateFailure::invalid("session workspace is unavailable"))?;
                #[cfg(not(unix))]
                let effective = canonical_tools_root_path(tools_root.as_deref())
                    .ok_or_else(|| CreateFailure::invalid("session workspace is unavailable"))?;
                let canonical = std::fs::canonicalize(&requested)
                    .map_err(|_| CreateFailure::invalid("session project root is unavailable"))?;
                let Some(canonical_text) = canonical.to_str() else {
                    return Err(CreateFailure::invalid(
                        "session project root does not match the workspace",
                    ));
                };
                if canonical != effective || !canonical.is_dir() {
                    return Err(CreateFailure::invalid(
                        "session project root does not match the workspace",
                    ));
                }
                Some(canonical_text.to_owned())
            }
            Some(requested) => Some(requested),
            None => None,
        };
        let (provider, live): (
            Arc<dyn ProviderPort + Send + Sync>,
            Option<Arc<LiveRunProvider>>,
        ) = match live_provider {
            true => {
                // Resolve the model at submit so picker changes apply to later runs.
                let live = Arc::new(LiveRunProvider::new(exploration_models.clone()));
                (live.clone(), Some(live))
            }
            #[cfg(any(test, feature = "testing"))]
            false if scripted_provider => (Arc::new(PerRunProvider::new()), None),
            false => (Arc::new(NoModelProvider::new()), None),
        };
        let mode = match execution {
            ExecutionMode::Container => {
                #[cfg(feature = "container")]
                {
                    let root = tools_root
                        .clone()
                        .ok_or_else(|| CreateFailure::invalid(CONTAINER_WORKSPACE_REQUIRED))?;
                    let gateway_image = _gateway_image
                        .clone()
                        .ok_or_else(|| CreateFailure::invalid(CONTAINER_IMAGES_REQUIRED))?;
                    let workload_image = _workload_image
                        .clone()
                        .ok_or_else(|| CreateFailure::invalid(CONTAINER_IMAGES_REQUIRED))?;
                    ToolsMode::Container {
                        root,
                        gateway_image,
                        workload_image,
                    }
                }
                #[cfg(not(feature = "container"))]
                {
                    return Err(CreateFailure::unavailable(CONTAINER_FEATURE_DISABLED));
                }
            }
            ExecutionMode::Local => {
                let disabled = !live_provider;
                #[cfg(any(test, feature = "testing"))]
                let disabled = scripted_provider || disabled;
                match (tools_root.as_deref(), permission_mode) {
                    #[cfg(unix)]
                    (Some(root), Some(PermissionMode::Unrestricted)) => ToolsMode::Unrestricted {
                        root: root.to_owned(),
                    },
                    #[cfg(not(unix))]
                    (Some(_), Some(PermissionMode::Unrestricted)) => {
                        return Err(CreateFailure::invalid(
                            "explicit unrestricted permission mode is unavailable on this platform",
                        ));
                    }
                    (Some(root), Some(PermissionMode::Strict)) => ToolsMode::RealFiles {
                        root: root.to_owned(),
                    },
                    (Some(root), Some(PermissionMode::Development)) => ToolsMode::Development {
                        root: root.to_owned(),
                    },
                    (Some(root), None) if strict_tools => ToolsMode::RealFiles {
                        root: root.to_owned(),
                    },
                    (Some(root), None) => ToolsMode::Development {
                        root: root.to_owned(),
                    },
                    (None, _) if disabled => ToolsMode::Disabled,
                    (None, _) => {
                        return Err(CreateFailure::invalid("session tools require --tools-root"));
                    }
                }
            }
        };
        let writable = !matches!(mode, ToolsMode::Disabled);
        #[allow(unused_mut)]
        let mut assembly = SessionAssembly::prepare(SessionToolsRequest {
            mode: &mode,
            project_root: project_root.as_deref().map(Path::new),
            settings: &tools_settings,
            #[cfg(unix)]
            mutation_ownership: Some(&mutation_ownership),
            #[cfg(all(
                target_os = "windows",
                target_arch = "x86_64",
                target_env = "msvc",
                feature = "windows-beta"
            ))]
            windows_beta: None,
            desktop_launcher: false,
        })?;
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        let commands = if task_views {
            let root = assembly
                .workspace
                .as_deref()
                .ok_or_else(|| CreateFailure::unsupported(TASK_VIEWS_UNAVAILABLE_MESSAGE))?;
            let owner =
                nxa_tools::SessionTasks::new(session.clone(), root, tools_settings.network_access)
                    .map_err(|_| CreateFailure::unsupported(TASK_VIEWS_UNAVAILABLE_MESSAGE))?;
            let shutdown = Arc::clone(&shutting_down);
            let owner = owner.with_authorization(move || !shutdown.load(Ordering::Acquire));
            assembly
                .install_commands(&owner)
                .map_err(|_| CreateFailure::unsupported(TASK_VIEWS_UNAVAILABLE_MESSAGE))?;
            Some(owner)
        } else {
            None
        };
        #[cfg(not(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        )))]
        let _ = (&session, task_views, &shutting_down);
        // Test-only hook, active only with `--scripted-provider` in fake mode:
        // the `eof-block` script calls this tool so a test can observe EOF
        // while a tool is still executing. Production configurations never
        // register it.
        #[cfg(any(test, feature = "testing"))]
        if scripted_provider && !live_provider && matches!(mode, ToolsMode::Disabled) {
            assembly.tools.extend(nxa_fakes::session_tools());
            assembly
                .tools
                .push(ToolRegistration::new(Arc::new(BlockingTestTool::new())));
        }
        #[cfg(all(test, unix))]
        let tools = assembly
            .tools
            .iter()
            .map(|tool| ToolRegistration::classified(Arc::clone(tool.port()), tool.access()))
            .collect::<Vec<_>>();
        let workspace = assembly.workspace.as_deref();
        let helpers = requested_helpers && live_provider && workspace.is_some();
        #[cfg(any(test, feature = "testing"))]
        let helpers = helpers && !scripted_provider;
        let (controls, helper_registration) = if helpers {
            let root = workspace
                .ok_or_else(|| CreateFailure::internal("helper project root is unavailable"))?;
            let reads = nxa_tools::project_read_tools(root, &tools_settings)
                .map_err(|_| CreateFailure::internal("helper tool wiring is invalid"))?;
            let handle = runtime_handle
                .ok_or_else(|| CreateFailure::internal("helper runtime is unavailable"))?;
            let live = live
                .as_ref()
                .ok_or_else(|| CreateFailure::internal("helper model binding is unavailable"))?;
            let live_handle: Arc<LiveRunProvider> = Arc::clone(live);
            let models: Arc<dyn nxa_bootstrap::delegation::ChildModels> = live_handle;
            let controls = nxa_bootstrap::delegation::Controls::new(handle, models, reads);
            // v1 Helpers are read-only project readers. A writable Helper
            // edit schema is never installed on this transport, including
            // under Unrestricted operator selection.
            let registration = HelperRegistration {
                tools: controls.registrations(),
                note: nxa_bootstrap::delegation::DELEGATION_NOTE,
                edit_schema: None,
            };
            (Some(controls), Some(registration))
        } else {
            (None, None)
        };
        let (runtime, streams) = assembly
            .build(limits, provider, history, "", helper_registration)
            .map_err(CreateFailure::from)?;
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        if commands.is_some() {
            runtime.bind_commands(None);
        }
        if let Some(controls) = controls {
            controls.bind(&runtime);
        }
        Ok(BuiltSession {
            runtime,
            streams,
            live,
            writable,
            helpers,
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            commands,
            #[cfg(all(test, unix))]
            tools,
        })
    }
    #[cfg(all(test, unix))]
    pub(super) fn build(self) -> Result<BuiltSession, CreateFailure> {
        self.build_with_handle(None)
    }
}

impl SessionReservation {
    pub(super) fn reserve(shared: &Arc<Shared>) -> Option<Self> {
        let mut pending = shared.pending_creates.lock().expect("sessions lockable");
        let sessions = shared.sessions.lock().expect("sessions lockable");
        if sessions.len() + *pending >= MAX_SESSIONS {
            return None;
        }
        *pending += 1;
        Some(Self {
            shared: Arc::clone(shared),
            committed: false,
        })
    }
    pub(super) fn commit(
        mut self,
        session: SessionId,
        model: Option<String>,
        built: BuiltSession,
    ) -> bool {
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        let task_views = built.commands.is_some();
        #[cfg(not(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        )))]
        let task_views = false;
        let entry = Arc::new(SessionEntry {
            runtime: built.runtime,
            last_run: Mutex::new(None),
            model,
            live_provider: built.live.clone(),
            submit_lock: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            commands: built.commands,
        });
        let mut pending = self
            .shared
            .pending_creates
            .lock()
            .expect("sessions lockable");
        let mut sessions = self.shared.sessions.lock().expect("sessions lockable");
        *pending -= 1;
        self.committed = true;
        if sessions.contains_key(&session)
            || (task_views && self.shared.shutting_down.load(Ordering::Acquire))
        {
            return false;
        }
        sessions.insert(session.clone(), entry);
        drop(sessions);
        drop(pending);
        spawn_forwarder(
            session,
            built.streams,
            Arc::clone(&self.shared.active),
            self.shared.data_clone_for_forwarder(),
            built.live,
        );
        true
    }
}

impl ActiveState {
    pub(super) fn new() -> Self {
        Self {
            inner: Mutex::new(ActiveInner::default()),
            notify: tokio::sync::Notify::new(),
        }
    }
    pub(super) fn begin_admission(&self, session: &SessionId) {
        self.inner
            .lock()
            .expect("active state lockable")
            .pending
            .push((session.clone(), None));
    }
    pub(super) fn abandon_admission(&self, session: &SessionId) {
        let mut inner = self.inner.lock().expect("active state lockable");
        inner.end_admission(session);
        drop(inner);
        self.notify.notify_waiters();
    }
    /// Registers an admitted run. Returns whether its terminal arrived early.
    pub(super) fn register(&self, session: SessionId, run: RunId) -> bool {
        let mut inner = self.inner.lock().expect("active state lockable");
        let early = inner.end_admission(&session).as_ref() == Some(&run);
        if !early {
            inner.active.push((session, run));
        }
        drop(inner);
        self.notify.notify_waiters();
        early
    }
    pub(super) fn finish(&self, session: &SessionId, run: &RunId) {
        let mut inner = self.inner.lock().expect("active state lockable");
        if let Some(index) = inner
            .active
            .iter()
            .position(|(id, active)| id == session && active == run)
        {
            inner.active.swap_remove(index);
        } else if let Some((_, early)) = inner.pending.iter_mut().find(|(id, _)| id == session) {
            *early = Some(run.clone());
        }
        drop(inner);
        self.notify.notify_waiters();
    }
    pub(super) fn has_session(&self, session: &SessionId) -> bool {
        self.inner
            .lock()
            .expect("active state lockable")
            .active
            .iter()
            .any(|(active, _)| active == session)
    }
    pub(super) fn snapshot(&self) -> Vec<(SessionId, RunId)> {
        self.inner
            .lock()
            .expect("active state lockable")
            .active
            .clone()
    }
    pub(super) fn session_for_run(&self, run: &RunId) -> Option<SessionId> {
        self.inner
            .lock()
            .expect("active state lockable")
            .active
            .iter()
            .find_map(|(session, active)| (active == run).then(|| session.clone()))
    }
}

impl PendingState {
    pub(super) fn new() -> Self {
        Self {
            ids: Mutex::new(HashSet::new()),
            notify: tokio::sync::Notify::new(),
        }
    }
    pub(super) fn insert(&self, id: &str) -> bool {
        let mut ids = self.ids.lock().expect("pending requests lockable");
        if ids.contains(id) {
            return false;
        }
        if ids.len() >= MAX_PENDING_REQUESTS {
            return false;
        }
        ids.insert(id.to_owned());
        true
    }
    pub(super) fn contains(&self, id: &str) -> bool {
        self.ids
            .lock()
            .expect("pending requests lockable")
            .contains(id)
    }
    pub(super) fn len(&self) -> usize {
        self.ids.lock().expect("pending requests lockable").len()
    }
    pub(super) fn remove(&self, id: &str) {
        self.ids
            .lock()
            .expect("pending requests lockable")
            .remove(id);
        self.notify.notify_waiters();
    }
    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Shared {
    pub(super) fn new(
        loaded: LoadedConfiguration,
        options: &Options,
        history: Option<SessionStoreHandle>,
        diagnostics: Option<nxa_session::diagnostics::DiagnosticLog>,
        diagnostics_failed: bool,
    ) -> Self {
        #[cfg(unix)]
        let workspace_root = options
            .tools_root
            .as_deref()
            .filter(|root| root.is_dir())
            .and_then(|root| root.to_str().map(str::to_owned));
        #[cfg(not(unix))]
        let workspace_root = canonical_tools_root(options.tools_root.as_deref());
        let execution = effective_execution(loaded.settings(), options.execution);
        let strict_tools = effective_strict_tools(loaded.settings(), options.strict_tools);
        let permission_mode = effective_permission_mode(
            loaded.settings(),
            options.strict_tools,
            execution,
            options.tools_root.as_deref(),
        );
        Self {
            config: Mutex::new(ConfigState {
                config: loaded.config().clone(),
                revision: 0,
            }),
            config_path: loaded.config_path().map(Path::to_owned),
            provider_settings: loaded.settings().provider().clone(),
            limits: loaded.settings().limits(),
            tools_settings: loaded.settings().tools().clone(),
            #[cfg(unix)]
            mutation_ownership: nxa_tools::MutationOwnership::default(),
            exploration_models: loaded.settings().server().exploration_models.clone(),
            tools_root: options.tools_root.clone(),
            workspace_root,
            strict_tools,
            permission_mode,
            execution,
            gateway_image: options.gateway_image.clone(),
            workload_image: options.workload_image.clone(),
            #[cfg(any(test, feature = "testing"))]
            scripted_provider: options.scripted_provider,
            local_reasoning: options.local_reasoning,
            diagnostics,
            diagnostics_failed,
            history,
            history_legacy_present: options.history_legacy_present.unwrap_or_else(|| {
                options
                    .history
                    .as_ref()
                    .is_some_and(|directory| directory.join("session-store.json").is_file())
            }),
            #[cfg(any(test, feature = "testing"))]
            test_hold_requests: test_hold_requests_path(options.scripted_provider),
            sessions: Mutex::new(HashMap::new()),
            pending_creates: Mutex::new(0),
            next_request: AtomicU64::new(1),
            shutting_down: Arc::new(AtomicBool::new(false)),
            active: Arc::new(ActiveState::new()),
            forwarder_data: OnceLock::new(),
        }
    }
    pub(super) fn session_plan(
        &self,
        session: SessionId,
        live_provider: bool,
        project_root: Option<String>,
        helpers: bool,
        task_views: bool,
    ) -> CreatePlan {
        CreatePlan {
            session,
            task_views,
            shutting_down: Arc::clone(&self.shutting_down),
            tools_settings: self.tools_settings.clone(),
            #[cfg(unix)]
            mutation_ownership: self.mutation_ownership.clone(),
            limits: self.limits,
            history: self.history.clone(),
            exploration_models: self.exploration_models.clone(),
            tools_root: self.tools_root.clone(),
            strict_tools: self.strict_tools,
            permission_mode: self.permission_mode,
            execution: self.execution,
            gateway_image: self.gateway_image.clone(),
            workload_image: self.workload_image.clone(),
            #[cfg(any(test, feature = "testing"))]
            scripted_provider: self.scripted_provider,
            live_provider,
            project_root,
            helpers,
        }
    }
    pub(super) fn data_clone_for_forwarder(&self) -> mpsc::Sender<WriterMsg> {
        self.forwarder_data
            .get()
            .expect("forwarder data channel is installed")
            .clone()
    }
    pub(super) fn capture_forwarder_channels(&self, data: mpsc::Sender<WriterMsg>) {
        let _ = self.forwarder_data.set(data);
    }
    pub(super) fn cancel_one(&self, session: &SessionId, run: &RunId) {
        if let Some(entry) = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(session)
            .cloned()
        {
            let request = RequestId::new(format!(
                "req-shutdown-{}",
                self.next_request.fetch_add(1, Ordering::SeqCst)
            ))
            .expect("counter request id is valid");
            let runtime = entry.runtime.clone();
            let run = run.clone();
            tokio::spawn(async move {
                let _ = runtime.cancel(CancelCommand { request, run }).await;
            });
        }
    }
}

impl CreateFailure {
    pub(super) fn invalid(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::InvalidInput,
            message,
        }
    }
    pub(super) fn internal(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::Internal,
            message,
        }
    }
    #[cfg(not(feature = "container"))]
    pub(super) fn unavailable(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::Unavailable,
            message,
        }
    }
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub(super) fn unsupported(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::UnsupportedCapability,
            message,
        }
    }
}

impl ActiveInner {
    pub(super) fn end_admission(&mut self, session: &SessionId) -> Option<RunId> {
        let index = self.pending.iter().position(|(id, _)| id == session)?;
        self.pending.swap_remove(index).1
    }
}
