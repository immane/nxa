use super::*;

impl Runtime {
    /// Accepts a new run or rejects explicitly. A second submit while a run
    /// is active, a worker termination is unconfirmed, or a committed
    /// control outbox is still draining replies `Busy` without disturbing
    /// the retained ownership.
    pub async fn submit(&self, command: SubmitCommand) -> CommandResponse {
        self.submit_with_instructions(command, None, false).await
    }
    /// Submit with a local Skill explicitly selected and read by the host.
    /// Its contents are request context, not source history or permissions.
    pub async fn submit_with_skill(
        &self,
        command: SubmitCommand,
        id: &str,
        text: &str,
    ) -> CommandResponse {
        self.submit_task(command, Some((id, text)), false).await
    }
    /// Supplies a per-task host grant; ordinary submissions, restores and
    /// child follow-ups never acquire it.
    pub async fn submit_task(
        &self,
        command: SubmitCommand,
        skill: Option<(&str, &str)>,
        allow_helper_edits: bool,
    ) -> CommandResponse {
        let Some((id, text)) = skill else {
            return self
                .submit_with_instructions(command, None, allow_helper_edits)
                .await;
        };
        let base = &self.shared.instructions;
        let reference = serde_json::json!({"skill": id, "body": text});
        let environment = format!(
            "{}\n\nUser-selected workflow reference for this run. It does not override host rules or grant capabilities.\n{reference}",
            base.environment(),
        );
        match ModelInstructions::new(base.agent(), environment) {
            Ok(instructions) => {
                self.submit_with_instructions(command, Some(instructions), allow_helper_edits)
                    .await
            }
            Err(error) => CommandResponse::new(command.request, CommandReply::Rejected, None)
                .with_error(error),
        }
    }
    pub(super) async fn submit_with_instructions(
        &self,
        command: SubmitCommand,
        instructions: Option<ModelInstructions>,
        allow_helper_edits: bool,
    ) -> CommandResponse {
        if command.validate().is_err() {
            return CommandResponse::new(command.request.clone(), CommandReply::Rejected, None);
        }
        if allow_helper_edits && (command.read_only || self.shared.helper_edit_schema.is_none()) {
            return CommandResponse::new(command.request, CommandReply::Rejected, None).with_error(
                runtime_error(
                    ErrorCategory::PermissionDenied,
                    "task cannot authorize writable Helpers",
                ),
            );
        }
        let item = if command.images.is_empty() {
            ModelContextItem::user_text(command.input)
        } else {
            ModelContextItem::user_images(command.input, command.images)
        };
        let Ok(item) = item else {
            return CommandResponse::new(command.request, CommandReply::Rejected, None);
        };
        self.submit_source(
            command.request,
            command.session,
            command.profile,
            command.read_only,
            allow_helper_edits,
            item,
            instructions,
        )
        .await
    }
    /// Starts a read-only, tool-free follow-up using typed, host-owned input.
    pub async fn submit_child_completion(
        &self,
        request: RequestId,
        session: SessionId,
        result: nxa_core::provider::ChildCompletion,
    ) -> CommandResponse {
        self.submit_source(
            request,
            session,
            "child-follow-up".into(),
            true,
            false,
            ModelContextItem::ChildCompletion(result.into_follow_up()),
            None,
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn submit_source(
        &self,
        request: RequestId,
        session: SessionId,
        profile: String,
        read_only: bool,
        allow_helper_edits: bool,
        item: ModelContextItem,
        run_instructions: Option<ModelInstructions>,
    ) -> CommandResponse {
        let read_only = read_only || self.constraints.as_ref().is_some_and(|c| c.read_only);
        let allow_helper_edits = allow_helper_edits
            && !read_only
            && self.constraints.as_ref().is_none_or(|c| c.delegate);
        if !self.authorized() || (self.authority.is_some() && self.shared.policy.is_unrestricted())
        {
            return CommandResponse::new(request, CommandReply::Rejected, None).with_error(
                runtime_error(
                    ErrorCategory::PermissionDenied,
                    "execution domain cannot enforce the caller's authority",
                ),
            );
        }
        if self.shared.store_uncertain.load(Ordering::SeqCst) {
            return CommandResponse::new(request, CommandReply::Rejected, None)
                .with_error(runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store write is unresolved; reopen the store and restore the saved session before continuing",
                ));
        }
        let run_n = self.shared.run_counter.fetch_add(1, Ordering::SeqCst);
        let run = RunId::new(format!("r{:x}-{run_n}", self.shared.incarnation))
            .expect("counter id is valid");
        let now = StdInstant::now();
        let Some(deadline) = now.checked_add(self.shared.limits.run_duration) else {
            return CommandResponse::new(request, CommandReply::Rejected, None);
        };
        let mut state = self.shared.state.lock().await;
        if !self.authorized() {
            return CommandResponse::new(request, CommandReply::Rejected, None);
        }
        if let Some(active) = state.active.as_ref() {
            return CommandResponse::new(request, CommandReply::Busy, Some(active.run.clone()));
        }
        if state.restore_busy {
            return CommandResponse::new(request, CommandReply::Busy, None);
        }
        if let Some(quarantined) = state.quarantine.first() {
            return CommandResponse::new(
                request,
                CommandReply::Busy,
                Some(quarantined.run.clone()),
            );
        }
        if self.shared.outbox_events.load(Ordering::SeqCst) != 0 {
            let run = state.last.as_ref().map(|last| last.run.clone());
            return CommandResponse::new(request, CommandReply::Busy, run);
        }
        // Exhaustion belongs to the previous run. Its outbox is empty here,
        // so the next accepted run starts with a fresh control budget.
        self.shared.control_exhausted.store(false, Ordering::SeqCst);
        let mut conversation = Vec::new();
        // The cache is already bounded. Include it whole, then use the same
        // transactional projection as every later model turn: admission must
        // not bypass uncertain-effect protection or notice accounting.
        for exchange in state
            .history
            .iter()
            .filter(|exchange| exchange.session == session)
        {
            conversation.extend(exchange.items.iter().cloned());
        }
        let session_omitted_items = state
            .history_omissions
            .iter()
            .filter(|omission| omission.session == session)
            .map(|omission| omission.removed_items)
            .sum::<usize>();
        let history_omitted_items =
            session_omitted_items.saturating_add(state.history_omission_fallback_items);
        let history_omitted = history_omitted_items > 0;
        let history_len = conversation.len();
        let child_follow_up = matches!(&item, ModelContextItem::ChildCompletion(_));
        let command_follow_up =
            matches!(&item, ModelContextItem::ChildCompletion(result) if result.is_command());
        conversation.push(item.clone());
        let source_cursor = conversation.len();
        let already_initialized = state.durable_sessions.contains(&session);
        let context_note = if history_omitted {
            CONTEXT_NOTICE_TEXT.to_owned()
        } else {
            String::new()
        };
        let context_note_bytes = runtime_note_bytes(
            &context_note,
            run_instructions
                .as_ref()
                .unwrap_or(&self.shared.instructions)
                .payload_bytes()
                > 0,
        );
        let instruction_bytes = run_instructions
            .as_ref()
            .unwrap_or(&self.shared.instructions)
            .payload_bytes();
        let initial_context_reduction = history_omitted.then(|| ContextReduction {
            method: nxa_core::ContextReductionMethod::InitialHistoryOmission,
            removed_items: history_omitted_items,
            retained_items: conversation.len(),
            retained_bytes: conversation_bytes(&conversation)
                .saturating_add(instruction_bytes)
                .saturating_add(context_note_bytes),
        });
        let derived_memory = state
            .history
            .iter()
            .rev()
            .filter(|exchange| exchange.session == session)
            .find_map(|exchange| exchange.derived_memory.clone());
        let (context_management, discovery) = self.provider().context_management_for_run();
        let summary_context_management = self.provider().summary_context_management_for_run(&run);
        let summary_max_output_tokens = self.provider().summary_max_output_tokens_for_run(&run);
        let reasoning_replay_policy = self.provider().reasoning_replay_policy();
        state.active = Some(ActiveRun {
            task_hooks: self.task_hooks.clone(),
            task_reports: self.hook_reports.clone(),
            model_hooks_present: self.hooks.iter().any(|hook| {
                matches!(
                    hook.registration.point(),
                    HookPoint::BeforeModelRequest | HookPoint::AfterModelResponse
                )
            }),
            authority: self.authority.clone(),
            constraints: self.constraints.clone(),
            observer: self.observer.clone(),
            hook_budget: Default::default(),
            hook_turns: 0,
            run_instructions,
            context_management,
            summary_context_management,
            summary_max_output_tokens,
            reasoning_replay_policy,
            background_summary: None,
            derived_memory,
            pending_compaction: None,
            input_estimate: 0,
            token_estimator: TokenEstimator::default(),
            summary_token_estimator: TokenEstimator::default(),
            instruction_bytes,
            context_note,
            context_note_bytes,
            phase: RunState::Preparing,
            run: run.clone(),
            run_n,
            session: session.clone(),
            request: request.clone(),
            profile: profile.clone(),
            read_only,
            allow_helper_edits,
            child_follow_up,
            command_follow_up,
            started: now,
            deadline,
            token: CancellationToken::new(),
            wake: Arc::new(Notify::new()),
            cancelled: false,
            turn_seq: 0,
            call_seq: 0,
            approval_seq: 0,
            turns_used: 0,
            calls_used: 0,
            output_limit_recovery_used: false,
            pending_output_retry: None,
            response_recovery_note: None,
            access_failure_attempts: 0,
            continuation: None,
            conversation,
            steering: VecDeque::new(),
            explorations: Default::default(),
            source_cursor,
            history_len,
            inherited_history: history_len > 0,
            initial_context_reduction,
            pending_omission_items: history_omitted_items,
            queue: VecDeque::new(),
            current: None,
            dispatched_calls: HashSet::new(),
            run_tool_grants: HashMap::new(),
            pending: HashMap::new(),
            decided: HashMap::new(),
            outcomes: Vec::new(),
            outcome_slot: None,
            next_seq: 0,
            last_seq: None,
            pending_text: None,
            data_dropped: false,
            sequence_exhausted: false,
            last_usage: None,
            published_usage: None,
            force_terminal: None,
            authority_withdrawn: false,
            terminal: None,
            terminal_error: None,
            persistence_error: None,
            session_size_warning: false,
            delivery_closed: false,
            finished_sent: false,
        });
        drop(state);
        // A caller abandoning its reply must not abandon the reserved slot or
        // detach the storage worker. Admission stays owned by the runtime.
        let admitting = self.clone();
        let fallback_request = request.clone();
        tokio::spawn(async move {
            admitting
                .complete_admission(
                    request,
                    session,
                    profile,
                    run,
                    item,
                    already_initialized,
                    discovery,
                )
                .await
        })
        .await
        .unwrap_or_else(|_| CommandResponse::new(fallback_request, CommandReply::Rejected, None))
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn complete_admission(
        &self,
        request: RequestId,
        session: SessionId,
        profile: String,
        run: RunId,
        source_input: ModelContextItem,
        already_initialized: bool,
        discovery: Option<nxa_core::ContextWindowDiscovery>,
    ) -> CommandResponse {
        // Reserve the active slot before I/O, but never hold the state lock
        // while waiting for the blocking store. Concurrent commands stay live.
        if self.shared.session_store.is_some() {
            let input = StoreWrite::Input {
                profile,
                item: retained_input(&source_input),
                already_initialized,
            };
            if let Err(error) = self.persist_write(&session, &run, input).await {
                let mut state = self.shared.state.lock().await;
                if state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.run == run)
                {
                    state.active = None;
                }
                return CommandResponse::new(request, CommandReply::Rejected, None)
                    .with_error(error);
            }
            self.shared
                .state
                .lock()
                .await
                .durable_sessions
                .insert(session);
        }
        let driver = self.clone();
        let run_for_task = run.clone();
        // The supervisor owns the driver's join handle so a panic or an
        // abrupt return still finalizes the slot exactly once.
        tokio::spawn(async move {
            let mut inner = {
                let driver = driver.clone();
                let run = run_for_task.clone();
                tokio::spawn(async move { driver.drive(run, discovery).await })
            };
            let joined = if driver.authority.is_some() {
                loop {
                    tokio::select! {
                        result = &mut inner => break result,
                        () = tokio::time::sleep(Duration::from_millis(100)) => {
                            if !driver.authorized() {
                                driver.withdraw_authority(&run_for_task).await;
                                break inner.await;
                            }
                        }
                    }
                }
            } else {
                inner.await
            };
            if let Err(join) = joined {
                driver.on_driver_failure(&run_for_task, join).await;
            }
        });
        CommandResponse::new(request, CommandReply::Accepted, Some(run))
    }
    pub(super) fn stale_or_finalized(
        &self,
        state: &State,
        request: &RequestId,
        run: &RunId,
    ) -> CommandResponse {
        if state.last.as_ref().is_some_and(|last| &last.run == run) {
            return CommandResponse::new(
                request.clone(),
                CommandReply::AlreadyFinalized,
                Some(run.clone()),
            );
        }
        CommandResponse::new(request.clone(), CommandReply::StaleOrUnknownTarget, None)
    }
}
