use super::*;

pub(super) fn submit_model_error(error: SessionBuildError) -> WireError {
    let (category, retry) = match error.kind() {
        SessionBuildErrorKind::CredentialUnavailable => {
            (ErrorCategory::Authentication, RetryGuidance::SafeToRetry)
        }
        _ => (ErrorCategory::InvalidInput, RetryGuidance::DoNotRetry),
    };
    static_error(category, "model-unavailable", error.message(), retry)
}
/// Resolves the requested model before acceptance. No run is started and no
/// binding is left behind when this fails.
pub(super) fn prepare_live_run(
    config: &UserConfig,
    config_path: Option<&Path>,
    _project: Option<&Path>,
    provider_settings: &ProviderSettings,
    limits: &Limits,
    model: &str,
) -> Result<PreparedRun, WireError> {
    let provider_id = if nxa_config::presets::free_model(model).is_some() {
        nxa_config::presets::FREE.id
    } else {
        config
            .model(model)
            .ok_or_else(|| {
                static_error(
                    ErrorCategory::InvalidInput,
                    "model-unavailable",
                    "selected model is unknown",
                    RetryGuidance::DoNotRetry,
                )
            })?
            .provider
            .as_str()
    };
    let (adapter, binding) = prepare_provider(
        config,
        provider_id,
        Some(model),
        provider_settings,
        limits,
        |config, credential| {
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            if config_path.is_none()
                && let Some(root) = _project
                && let nxa_config::CredentialRef::Stored { provider } = credential
            {
                return nxa_config::WindowsConfigStore::open_for_project(root)?
                    .resolve_stored(config, provider);
            }
            crate::resolve_credential(config, config_path, credential)
        },
    )
    .map_err(submit_model_error)?;
    let settings = adapter.context_management();
    let protocol = binding
        .as_ref()
        .map_or(ProtocolKind::ChatCompletions, |(profile, _)| {
            profile.protocol
        });
    let discovery = if adapter.supports_context_discovery() {
        binding.map(|(profile, entry)| {
            let cache_key = format!("{:?}", (&entry.provider, &entry.id, &profile.endpoint));
            DiscoveryPlan {
                cache_key,
                profile,
                model_name: entry.name.clone(),
                provider_settings: provider_settings.clone(),
            }
        })
    } else {
        None
    };
    Ok(PreparedRun {
        adapter: Arc::new(adapter),
        settings,
        discovery,
        protocol,
        parent: ParentSelection {
            config: config.clone(),
            config_path: config_path.map(Path::to_owned),
            provider_settings: provider_settings.clone(),
            active_model: model.to_owned(),
        },
    })
}
pub(super) async fn steer(
    shared: &Arc<Shared>,
    id: &str,
    session: &SessionId,
    run: &RunId,
    request: RequestId,
    text: &str,
) -> Value {
    if text.is_empty() || text.len() > nxa_core::commands::MAX_INPUT_BYTES {
        return rejected(
            id,
            ErrorCategory::InvalidInput,
            "invalid-steer-request",
            "steering input is invalid",
        );
    }
    // Ownership is exact: the active run must belong to this live session.
    if shared.active.session_for_run(run).as_ref() != Some(session) {
        return stale_reply(id, "run is unknown");
    }
    let entry = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .get(session)
        .cloned();
    let Some(entry) = entry else {
        return stale_reply(id, "session is unknown");
    };
    match entry.runtime.steer(run, request, text).await {
        Some(_receipt) => reply(id, CommandReply::Accepted, None, None),
        None => stale_reply(id, "the run no longer accepts steering"),
    }
}
pub(super) async fn submit(
    shared: &Arc<Shared>,
    id: &str,
    command: SubmitCommand,
    skill: Option<String>,
    model: Option<String>,
) -> Value {
    let Some((entry, _lock)) = lock_session_entry(shared, &command.session).await else {
        return stale_reply(id, "session is unknown");
    };
    let run_model = model.or_else(|| entry.model.clone());
    let live_binding = match (entry.live_provider.as_ref(), run_model.as_deref()) {
        (Some(live), Some(requested)) => Some((live, requested)),
        // A scripted session without a live binding keeps its existing
        // provider even when the client sends an explicit model field.
        #[cfg(any(test, feature = "testing"))]
        (None, _) if shared.scripted_provider => None,
        _ => {
            return rejected(
                id,
                ErrorCategory::InvalidInput,
                "no-model",
                NO_MODEL_MESSAGE,
            );
        }
    };
    let skill_body = match skill.as_deref() {
        None => None,
        Some(skill) => match load_skill(shared, skill) {
            Ok(body) => Some((skill.to_owned(), body)),
            Err(message) => {
                return rejected(
                    id,
                    ErrorCategory::InvalidInput,
                    "skill-unavailable",
                    message,
                );
            }
        },
    };
    let mut prepared_owned = false;
    if let Some((live, requested)) = live_binding {
        // Preparing another protocol changes adapter_identity. The submit
        // lock covers registration, but not the accepted run's later turns.
        if shared.active.has_session(&command.session) {
            return reply(id, CommandReply::Busy, None, None);
        }
        let prepared = {
            let state = shared.config.lock().expect("configuration lockable");
            prepare_live_run(
                &state.config,
                shared.config_path.as_deref(),
                shared.tools_root.as_deref(),
                &shared.provider_settings,
                &shared.limits,
                requested,
            )
        };
        match prepared {
            Ok(prepared) => {
                if !live.prepare(prepared) {
                    // The previous accepted run still owns its unconsumed
                    // binding until its terminal is forwarded. Admitting now
                    // could silently bind the new run to the wrong model.
                    return reply(id, CommandReply::Busy, None, None);
                }
                prepared_owned = true;
            }
            Err(error) => {
                return reply(id, CommandReply::Rejected, Some(error), None);
            }
        }
    }
    let session = command.session.clone();
    shared.active.begin_admission(&session);
    let response = match skill_body.as_ref() {
        Some((skill_id, body)) => {
            entry
                .runtime
                .submit_with_skill(command, skill_id, body)
                .await
        }
        None => entry.runtime.submit(command).await,
    };
    let mut result = None;
    if response.reply() == CommandReply::Accepted
        && let Some(run) = response.run()
    {
        if prepared_owned {
            live_accept(&entry, run);
        }
        *entry.last_run.lock().expect("last run lockable") = Some(run.clone());
        let ended_early = shared.active.register(session, run.clone());
        if ended_early {
            live_release(&entry, run);
        }
        result = Some(json!({ "run": run.as_str(), "model": run_model }));
    } else {
        shared.active.abandon_admission(&session);
        if prepared_owned {
            live_discard(&entry);
        }
    }
    response_reply(id, response, result)
}
pub(super) fn live_accept(entry: &SessionEntry, run: &RunId) {
    if let Some(live) = &entry.live_provider {
        live.accept(run);
    }
}
pub(super) fn live_discard(entry: &SessionEntry) {
    if let Some(live) = &entry.live_provider {
        live.discard();
    }
}
pub(super) fn live_release(entry: &SessionEntry, run: &RunId) {
    if let Some(live) = &entry.live_provider {
        live.release(run);
    }
}
pub(super) async fn approval(
    shared: &Arc<Shared>,
    id: &str,
    command: nxa_core::ApproveCommand,
    kind: ApprovalKind,
) -> Value {
    let Some((_, entry)) = session_for_run(shared, &command.run) else {
        return stale_reply(id, "run is unknown");
    };
    let response = match kind {
        ApprovalKind::Approve => entry.runtime.approve(command).await,
        ApprovalKind::ApproveDirectory => entry.runtime.approve_session_directory(command).await,
    };
    response_reply(id, response, None)
}
pub(super) fn session_for_run(
    shared: &Arc<Shared>,
    run: &RunId,
) -> Option<(SessionId, Arc<SessionEntry>)> {
    let sessions = shared.sessions.lock().expect("sessions lockable");
    if let Some(session) = shared.active.session_for_run(run)
        && let Some(entry) = sessions.get(&session)
    {
        return Some((session, Arc::clone(entry)));
    }
    sessions
        .iter()
        .find(|(_, entry)| entry.last_run.lock().expect("last run lockable").as_ref() == Some(run))
        .map(|(session, entry)| (session.clone(), Arc::clone(entry)))
}
pub(super) async fn shutdown(context: &Context, budget: Duration, wait_for_delivery: bool) -> i32 {
    context.shared.shutting_down.store(true, Ordering::Release);
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    request_close_task_owners(&context.shared);
    // The active-run snapshot excludes Helpers whose parent already ended.
    for entry in context
        .shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .values()
    {
        entry.runtime.stop_explorations();
    }
    if wait_for_delivery {
        let deadline = Instant::now() + budget;
        loop {
            let active_notify = context.shared.active.notify.notified();
            let pending_notify = context.pending.notify.notified();
            let active = context.shared.active.snapshot();
            if active.is_empty() && context.pending.is_empty() {
                break;
            }
            for (session, run) in &active {
                context.shared.cancel_one(session, run);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            tokio::select! {
                () = active_notify => {}
                () = pending_notify => {}
                () = tokio::time::sleep(remaining) => break,
            }
        }
    } else {
        for (session, run) in context.shared.active.snapshot() {
            context.shared.cancel_one(&session, &run);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // EOF, framing loss and stdout failure all release ownership here. Stop
    // admission and wait for every owned command process group before exit.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    {
        let shared = Arc::clone(&context.shared);
        let _ = tokio::task::spawn_blocking(move || close_task_owners(&shared)).await;
    }

    let (ack_tx, ack_rx) = oneshot::channel();
    if context
        .control
        .send(WriterMsg::Barrier(ack_tx))
        .await
        .is_ok()
    {
        let _ = tokio::time::timeout(Duration::from_secs(1), ack_rx).await;
    }
    let _ = context.control.send(WriterMsg::Stop).await;
    0
}

impl LiveRunProvider {
    pub(super) fn new(allowed_models: Vec<String>) -> Self {
        Self {
            capabilities: ProviderCapabilities {
                text: true,
                streaming: true,
                tool_calls: true,
                structured_output: false,
                usage_reporting: true,
                max_context_items: None,
                max_output_bytes: None,
            },
            state: Mutex::new(LiveRunState::default()),
            discovered_context: Arc::new(Mutex::new(HashMap::new())),
            protocol: AtomicU8::new(0),
            allowed_models,
        }
    }
    /// Stores a resolved binding unless a previous accepted run still owns an
    /// unconsumed one. Returns whether this submit owns the stored binding.
    pub(super) fn prepare(&self, prepared: PreparedRun) -> bool {
        let protocol = prepared.protocol;
        let mut state = self.state.lock().expect("live provider lockable");
        if state.pending.is_some() {
            return false;
        }
        state.pending = Some(prepared);
        state.pending_run = None;
        self.protocol
            .store(protocol_code(protocol), Ordering::SeqCst);
        true
    }
    pub(super) fn accept(&self, run: &RunId) {
        let mut state = self.state.lock().expect("live provider lockable");
        let parent = state.pending.as_ref().map(|pending| pending.parent.clone());
        if let Some(parent) = parent {
            state.pending_run = Some(run.clone());
            state.parents.insert(run.clone(), parent);
        }
    }
    pub(super) fn discard(&self) {
        let mut state = self.state.lock().expect("live provider lockable");
        if state.pending_run.is_none() {
            state.pending = None;
        }
    }
    pub(super) fn release(&self, run: &RunId) {
        let mut state = self.state.lock().expect("live provider lockable");
        state.active.remove(run);
        state.parents.remove(run);
        if state.pending_run.as_ref() == Some(run) {
            state.pending = None;
            state.pending_run = None;
        }
    }
    pub(super) fn adapter_for_run(&self, run: &RunId) -> Option<Arc<OpenAiProvider>> {
        let mut state = self.state.lock().expect("live provider lockable");
        if let Some(adapter) = state.active.get(run) {
            return Some(Arc::clone(adapter));
        }
        let prepared = state.pending.take()?;
        state.pending_run = None;
        state.parents.insert(run.clone(), prepared.parent.clone());
        state
            .active
            .insert(run.clone(), Arc::clone(&prepared.adapter));
        Some(prepared.adapter)
    }
    pub(super) fn run_turn(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: Option<&(dyn Fn(ProviderEvent) + Send + Sync)>,
        summary: bool,
    ) -> Vec<ProviderEvent> {
        let Some(adapter) = self.adapter_for_run(request.run()) else {
            return vec![ProviderEvent::Failed(
                AgentError::new(
                    ErrorCategory::InvalidInput,
                    NO_MODEL_MESSAGE,
                    RetryGuidance::DoNotRetry,
                )
                .expect("static no-model message builds"),
            )];
        };
        match (summary, sink) {
            (true, Some(sink)) => adapter.stream_summary_with_sink(request, context, sink),
            (true, None) => adapter.stream_summary(request, context),
            (false, Some(sink)) => adapter.stream_with_sink(request, context, sink),
            (false, None) => adapter.stream(request, context),
        }
    }
}
