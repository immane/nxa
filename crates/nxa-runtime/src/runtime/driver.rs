use super::*;

impl Runtime {
    pub(super) async fn drive(
        &self,
        run: RunId,
        discovery: Option<nxa_core::ContextWindowDiscovery>,
    ) {
        let (request, child, read_only) = {
            let state = self.shared.state.lock().await;
            match state.active.as_ref() {
                Some(active) if active.run == run => (
                    active.request.clone(),
                    match active.conversation.get(active.history_len) {
                        Some(ModelContextItem::ChildCompletion(result))
                            if active.child_follow_up =>
                        {
                            Some(result.clone())
                        }
                        _ => None,
                    },
                    active.read_only,
                ),
                _ => return,
            }
        };
        // The input may already be durable. Publish the accepted run's start
        // before settling its withdrawal so the terminal lifecycle sequence
        // remains authoritative; a closed observer cannot change the outcome.
        if !self.authorized() {
            let _ = self
                .publish_control(&run, EventPayload::RunStarted { request })
                .await;
            self.finish_run(&run, RunOutcome::Refused, None).await;
            return;
        }
        if self
            .publish_control(&run, EventPayload::RunStarted { request })
            .await
            .is_err()
        {
            self.finish_run(&run, RunOutcome::Cancelled, None).await;
            return;
        }
        for point in [HookPoint::BeforeTask, HookPoint::BeforeRun] {
            if let Err(terminal) = self.gate(&run, point, None).await {
                self.finish_run(&run, terminal.outcome, terminal.error)
                    .await;
                return;
            }
        }
        // Reserve the allocation before any port can change its access mode.
        let _container_lease;
        if self.shared.policy.is_container() {
            let ports: Vec<_> = self
                .shared
                .tools
                .values()
                .map(|tool| Arc::clone(&tool.port))
                .collect();
            // Retain the active run until preparation settles, even if cancelled.
            let driver = self.clone();
            let prepared = tokio::task::spawn_blocking(move || {
                let mut lease = None;
                for port in &ports {
                    if !driver.authorized() {
                        return Err("container authority withdrawn");
                    }
                    lease = port.acquire_mode_lease(read_only)?;
                    if lease.is_some() {
                        break;
                    }
                }
                for port in &ports {
                    if !driver.authorized() {
                        return Err("container authority withdrawn");
                    }
                    port.prepare_run_mode(read_only)?;
                }
                Ok(lease)
            })
            .await
            .unwrap_or(Err("container preparation worker failed"));
            if !self.authorized() {
                self.finish_run(&run, RunOutcome::Refused, None).await;
                return;
            }
            _container_lease = match prepared {
                Ok(lease) => lease,
                Err(message) => {
                    self.finish_run(
                        &run,
                        RunOutcome::Failed,
                        Some(runtime_error(ErrorCategory::ToolFailure, message)),
                    )
                    .await;
                    return;
                }
            };
            let cancelled = self
                .shared
                .state
                .lock()
                .await
                .active
                .as_ref()
                .is_none_or(|active| active.run != run || active.cancelled);
            if cancelled {
                self.finish_run(&run, RunOutcome::Cancelled, None).await;
                return;
            }
        }
        if let Some(child) = child
            && self
                .publish_control(&run, EventPayload::ChildDelivered(child))
                .await
                .is_err()
        {
            self.finish_run(&run, RunOutcome::Cancelled, None).await;
            return;
        }
        // The operation owns its admission snapshot. Retain the run until it
        // returns so cancellation cannot release a slot with work still active.
        if let Some(discovery) = discovery {
            let started = StdInstant::now();
            let window = match tokio::task::spawn_blocking(discovery).await {
                Ok(settings) => settings,
                Err(_) => {
                    let terminal = Terminal::failed_internal("context discovery worker failed");
                    self.finish_run(&run, terminal.outcome, terminal.error)
                        .await;
                    return;
                }
            };
            self.shared.diagnostic(format_args!(
                "nxa-runtime: context discovery outcome={} elapsed_ms={} window_tokens={:?}",
                if window.is_some() {
                    "discovered"
                } else {
                    "unknown"
                },
                started.elapsed().as_millis(),
                window.map(|window| window.tokens()),
            ));
            let mut state = self.shared.state.lock().await;
            let Some(active) = state.active.as_mut().filter(|active| active.run == run) else {
                return;
            };
            if active.context_management.window.is_none() {
                active.context_management.window = window;
            }
        }
        let (outcome, error) = self.run_loop(&run).await;
        self.finish_run(&run, outcome, error).await;
    }
    pub(super) async fn run_loop(&self, run: &RunId) -> (RunOutcome, Option<AgentError>) {
        let mut phase = RunState::Preparing;
        loop {
            let step: Result<RunState, Terminal> = match phase {
                RunState::Idle => Err(Terminal::cancelled()),
                RunState::Preparing => self.on_preparing(run).await,
                RunState::CallingModel => self.on_calling_model(run).await,
                RunState::ValidatingTools => self.on_validating(run).await,
                RunState::AwaitingApproval => self.on_awaiting(run).await,
                RunState::ExecutingTool => self.on_executing(run).await,
                RunState::RecordingResult => self.on_recording(run).await,
                RunState::Finished => return self.take_terminal(run).await,
            };
            match step {
                Ok(next) => {
                    self.set_phase(run, next).await;
                    phase = next;
                }
                Err(terminal) => {
                    self.set_terminal(run, terminal.outcome, terminal.error)
                        .await;
                    self.set_phase(run, RunState::Finished).await;
                    phase = RunState::Finished;
                }
            }
        }
    }
    pub(super) async fn on_preparing(&self, run: &RunId) -> Result<RunState, Terminal> {
        self.gate(run, HookPoint::BeforeTurn, None).await?;
        let state = self.shared.state.lock().await;
        let Some(active) = state.active.as_ref() else {
            return Err(Terminal::cancelled());
        };
        if active.terminal.is_some() {
            return Ok(RunState::Finished);
        }
        if &active.run != run || active.cancelled || active.token.is_cancelled() {
            return Err(Terminal::cancelled());
        }
        if state.history_safety_exhausted {
            return Err(Terminal::limit(
                "uncertain history retention budget exhausted",
            ));
        }
        if StdInstant::now() >= active.deadline {
            return Err(Terminal::limit("run duration exhausted"));
        }
        if self
            .shared
            .limits
            .check_model_turns(active.turns_used)
            .is_err()
        {
            return Err(Terminal::limit("model turn budget exhausted"));
        }
        Ok(RunState::CallingModel)
    }
    pub(super) async fn set_phase(&self, run: &RunId, phase: RunState) {
        let mut state = self.shared.state.lock().await;
        if let Some(active) = state.active.as_mut()
            && &active.run == run
        {
            active.phase = phase;
        }
    }
}
