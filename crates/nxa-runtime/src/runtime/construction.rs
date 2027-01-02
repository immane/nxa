use super::*;

impl Runtime {
    #[cfg(all(unix, feature = "session-tasks-internal"))]
    /// Bind a command lease before the first run, even for explicit-only collection.
    pub fn bind_commands(&self, commands: Option<Arc<nxa_schedule::command::Commands>>) {
        self.shared.commands.get_or_init(|| commands);
    }
    /// Routes metadata-only runtime diagnostics to a host-owned writer instead
    /// of stderr. Install before submitting runs; the host owns file retention.
    /// Write failure falls back to redirected (never terminal) stderr.
    #[must_use]
    pub fn with_diagnostic_writer(self, writer: impl std::io::Write + Send + 'static) -> Self {
        *self
            .shared
            .diagnostic_writer
            .lock()
            .expect("diagnostic writer lock") = Some(Box::new(writer));
        self.log_initial_context_budget();
        self
    }
    pub(super) fn log_initial_context_budget(&self) {
        let settings = self.provider().context_management();
        self.shared.diagnostic(format_args!(
            "nxa-runtime: context budget configured_items={} effective_items={} initial_window_tokens={:?} initial_max_bytes={}",
            self.shared.limits.retained_context_items,
            self.shared.context_items_bound,
            settings.window.map(|window| window.tokens()),
            settings.max_conversation_bytes(),
        ));
    }
    /// Fallible production constructor: validates limits, provider
    /// capabilities, and every host registration (one `describe()` call per
    /// tool, exact M0 revision, no duplicate names, closed-schema compile)
    /// before any run can start. The access classification is taken from the
    /// host [`ToolRegistration`], never from the tool's own descriptor.
    pub fn try_new(
        config: RuntimeConfig,
        provider: Arc<dyn ProviderPort + Send + Sync>,
        tools: Vec<ToolRegistration>,
    ) -> Result<(Self, EventStreams), AgentError> {
        Self::try_new_with_instructions(config, provider, tools, ModelInstructions::default())
    }
    /// Constructs a runtime with an immutable host-authorized instruction snapshot.
    /// Instructions are not conversation history and never authorize tools.
    /// Existing callers opt out through the empty default in [`Self::try_new`].
    pub fn try_new_with_instructions(
        config: RuntimeConfig,
        provider: Arc<dyn ProviderPort + Send + Sync>,
        tools: Vec<ToolRegistration>,
        instructions: ModelInstructions,
    ) -> Result<(Self, EventStreams), AgentError> {
        Self::try_new_inner(config, provider, tools, instructions, None)
    }
    /// Constructs a runtime with an explicit session store. Tool intents are
    /// durably recorded before dispatch and observed outcomes and accepted
    /// source items are recorded afterward. Restore commands and terminal
    /// checkpoints are not yet wired; terminal persistence therefore remains
    /// `Ephemeral` unless a required write failed.
    pub fn try_new_with_session_store(
        config: RuntimeConfig,
        provider: Arc<dyn ProviderPort + Send + Sync>,
        tools: Vec<ToolRegistration>,
        instructions: ModelInstructions,
        store: Box<dyn SessionStore + Send>,
    ) -> Result<(Self, EventStreams), AgentError> {
        Self::try_new_inner(
            config,
            provider,
            tools,
            instructions,
            Some(Arc::new(StdMutex::new(store))),
        )
    }
    /// Constructs a runtime using a store handle shared with other runtimes.
    /// Each instance retains independent run/history state while store access
    /// is serialized through the common owner.
    pub fn try_new_with_session_store_handle(
        config: RuntimeConfig,
        provider: Arc<dyn ProviderPort + Send + Sync>,
        tools: Vec<ToolRegistration>,
        instructions: ModelInstructions,
        store: SessionStoreHandle,
    ) -> Result<(Self, EventStreams), AgentError> {
        Self::try_new_inner(
            config,
            provider,
            tools,
            instructions,
            Some(store.project_handle(None)?.0),
        )
    }
    pub(super) fn try_new_inner(
        config: RuntimeConfig,
        provider: Arc<dyn ProviderPort + Send + Sync>,
        mut tools: Vec<ToolRegistration>,
        instructions: ModelInstructions,
        session_store: Option<Arc<StdMutex<Box<dyn SessionStore + Send>>>>,
    ) -> Result<(Self, EventStreams), AgentError> {
        config.limits.validate()?;
        if config.policy.is_container() {
            config.policy.validate()?;
        }
        let capabilities = provider.capabilities();
        if !capabilities.text {
            return Err(runtime_error(
                ErrorCategory::UnsupportedCapability,
                "provider cannot generate text",
            ));
        }
        if capabilities.tool_calls
            && !config.policy.is_container()
            && tools.len() < nxa_core::provider::MAX_TOOL_DEFINITIONS
            && let Some(store) = session_store.clone()
        {
            let archive_id = ToolId::new(archive::HOST_ARCHIVE_TOOL, nxa_core::M0_REVISION)
                .expect("static archive tool identity");
            let already_registered = tools
                .iter()
                .any(|tool| tool.port().describe().id().name() == archive::HOST_ARCHIVE_TOOL);
            if !already_registered
                && !config
                    .policy
                    .requires_approval(ToolAccess::Read, &archive_id)
            {
                tools.push(ToolRegistration::read(Arc::new(archive::ArchivePort::new(
                    store,
                )?)));
            }
        }
        if !tools.is_empty() && !capabilities.tool_calls {
            return Err(runtime_error(
                ErrorCategory::UnsupportedCapability,
                "provider cannot call tools",
            ));
        }
        if tools.len() > nxa_core::provider::MAX_TOOL_DEFINITIONS {
            return Err(runtime_error(
                ErrorCategory::ResourceLimit,
                "too many registered tools",
            ));
        }
        let mut registry: HashMap<String, RegisteredTool> = HashMap::new();
        let mut tool_definitions = Vec::with_capacity(tools.len());
        for registration in tools {
            let (tool, access) = registration.into_parts();
            let spec = tool.describe();
            let id = spec.id().clone();
            if !config
                .policy
                .accepts_tool_revision(id.name(), id.revision())
            {
                return Err(runtime_error(
                    ErrorCategory::InvalidInput,
                    "tool revision is not the M0 revision",
                ));
            }
            if registry.contains_key(id.name()) {
                return Err(runtime_error(
                    ErrorCategory::InvalidInput,
                    "duplicate tool registration",
                ));
            }
            let schema = CompiledSchema::compile(spec.input_schema_json())?;
            tool_definitions.push(spec.clone());
            registry.insert(
                id.name().to_owned(),
                RegisteredTool {
                    spec,
                    schema,
                    port: tool,
                    access,
                },
            );
        }
        let effective_output_budget = config
            .limits
            .max_tool_output_bytes
            .min(Limits::M0_TEST_TOOL_OUTPUT_BYTES)
            .min(
                capabilities
                    .max_output_bytes
                    .map_or(usize::MAX, |bytes| bytes as usize),
            );
        if effective_output_budget == 0 {
            return Err(runtime_error(
                ErrorCategory::UnsupportedCapability,
                "provider declares no usable output budget",
            ));
        }
        let context_items_bound = config
            .limits
            .retained_context_items
            .min(nxa_core::provider::MAX_CONVERSATION_ITEMS)
            .min(
                capabilities
                    .max_context_items
                    .map_or(usize::MAX, |items| items as usize),
            );
        if context_items_bound == 0 {
            return Err(runtime_error(
                ErrorCategory::UnsupportedCapability,
                "provider declares no usable context budget",
            ));
        }
        let (data_tx, data_rx) = mpsc::channel(config.limits.event_data_capacity);
        let (control_tx, control_rx) = mpsc::channel(config.limits.event_control_capacity);
        let shared = Arc::new(Shared {
            #[cfg(test)]
            dispatch_probe: StdMutex::new(None),
            live_reasoning: AtomicBool::new(false),
            diagnostic_writer: StdMutex::new(None),
            instructions,
            limits: config.limits,
            effective_output_budget,
            context_items_bound,
            policy: config.policy,
            session_directories: StdMutex::new(HashMap::new()),
            session_tool_grants: StdMutex::new(HashMap::new()),
            has_approval_handler: config.has_approval_handler,
            provider,
            tools: registry,
            tool_definitions,
            helper_edit_schema: None,
            #[cfg(all(unix, feature = "session-tasks-internal"))]
            commands: Default::default(),
            session_store,
            store_uncertain: AtomicBool::new(false),
            state: Mutex::new(State {
                active: None,
                restore_busy: false,
                last: None,
                history: VecDeque::new(),
                history_omissions: Vec::new(),
                history_omission_fallback_items: 0,
                history_safety_exhausted: false,
                durable_sessions: HashSet::new(),
                quarantine: Vec::new(),
                next_quarantine_id: 0,
            }),
            data_tx,
            control_tx,
            outbox: StdMutex::new(VecDeque::new()),
            outbox_events: AtomicUsize::new(0),
            outbox_bytes: AtomicUsize::new(0),
            control_exhausted: AtomicBool::new(false),
            flushing: AtomicBool::new(false),
            control_closed: AtomicBool::new(false),
            incarnation: next_incarnation(),
            run_counter: AtomicU64::new(1),
            terminal_changed: Notify::new(),
            side_question_active: AtomicBool::new(false),
            exploration_workers: Default::default(),
        });
        let runtime = Self {
            shared,
            provider_override: None,
            observer: None,
            decision_provider: None,
            hooks: Arc::default(),
            hook_reports: None,
            task_hooks: Arc::default(),
            context_source: None,
            constraints: None,
            authority: None,
        };
        runtime.log_initial_context_budget();
        Ok((
            runtime,
            EventStreams {
                data: data_rx,
                control: control_rx,
            },
        ))
    }
    /// Compatibility constructor for fixed test wiring. Production callers
    /// use [`Self::try_new`]; invalid test wiring panics here instead of
    /// producing a runtime that hangs or misreports.
    pub fn new(
        config: RuntimeConfig,
        provider: Arc<dyn ProviderPort + Send + Sync>,
        tools: Vec<ToolRegistration>,
    ) -> (Self, EventStreams) {
        Self::try_new(config, provider, tools)
            .expect("test-only runtime wiring must be valid; use Runtime::try_new in production")
    }
}
