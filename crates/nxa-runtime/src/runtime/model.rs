use super::*;

impl Runtime {
    pub(super) async fn on_calling_model(&self, run: &RunId) -> Result<RunState, Terminal> {
        self.gate(run, HookPoint::BeforeContextAssembly, None)
            .await?;
        self.gate(run, HookPoint::BeforeContextCompaction, None)
            .await?;
        context_compaction::drive_background_summary(self, run).await?;
        let map_phase = {
            let state = self.shared.state.lock().await;
            state
                .active
                .as_ref()
                .filter(|active| &active.run == run)
                .and_then(|active| active.pending_compaction.as_ref())
                .is_some_and(|stage| stage.summary_map)
        };
        if map_phase
            && let Err(terminal) = context_compaction::execute_summary_map_phase(self, run).await
        {
            let mut state = self.shared.state.lock().await;
            if let Some(active) = state.active.as_mut().filter(|active| &active.run == run) {
                active.pending_compaction = None;
            }
            return Err(terminal);
        }
        let pending_summary = {
            let state = self.shared.state.lock().await;
            state
                .active
                .as_ref()
                .filter(|active| &active.run == run)
                .is_some_and(|active| active.pending_compaction.is_some())
        };
        if !pending_summary {
            self.deliver_steering(run).await?;
        }
        let (mut request, context, mut turn, deadline, mut started_payload, summary_call) = {
            let mut state = self.shared.state.lock().await;
            let Some(active) = state.active.as_mut() else {
                return Err(Terminal::cancelled());
            };
            if active.terminal.is_some() {
                return Ok(RunState::Finished);
            }
            if &active.run != run || active.cancelled || active.token.is_cancelled() {
                return Err(Terminal::cancelled());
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
            if active.command_follow_up && active.turn_seq != 0 {
                return Err(Terminal::limit(
                    "command follow-up allows one model request",
                ));
            }
            let compacted = if active.pending_compaction.is_some() {
                // The staged summary owns the transaction; a second reduction
                // would invalidate its snapshot before the atomic commit.
                None
            } else {
                match compact_live_context(&self.shared, active) {
                    Ok(reduction) => reduction,
                    Err(_)
                        if context_compaction::byte_projection_deferred(&self.shared, active) =>
                    {
                        None
                    }
                    Err(terminal) => return Err(terminal),
                }
            };
            let initial = active.initial_context_reduction.take();
            let combined_reduction = compacted.is_some() && initial.is_some();
            let mut reduction = match (compacted, initial) {
                (Some(mut compacted), Some(initial)) => {
                    compacted.removed_items = compacted
                        .removed_items
                        .saturating_add(initial.removed_items);
                    Some(compacted)
                }
                (Some(compacted), None) | (None, Some(compacted)) => Some(compacted),
                (None, None) => None,
            };
            if let Some(reduction) = reduction.as_mut() {
                if combined_reduction {
                    reduction.method = nxa_core::ContextReductionMethod::Combined;
                }
                reduction.retained_items = active.conversation.len();
                reduction.retained_items += usize::from(active.derived_memory.is_some());
                reduction.retained_bytes = conversation_bytes(&active.conversation)
                    .saturating_add(active.instruction_bytes)
                    .saturating_add(active.context_note_bytes)
                    .saturating_add(context_compaction::projection_overhead(
                        active,
                        &active.context_note,
                    ));
            }
            if let Some(reduction) = reduction {
                publish_context_reduction(&self.shared, active, run, reduction);
            }
            let turn_n = active.turn_seq;
            active.turn_seq += 1;
            let turn = TurnId::new(format!(
                "t{:x}-{}-{turn_n}",
                self.shared.incarnation, active.run_n
            ))
            .map_err(|_| Terminal::failed_internal("turn identity is invalid"))?;
            let request = match context_compaction::prepare_context_request_inner(
                &self.shared,
                active,
                &turn,
            )? {
                context_compaction::PreparedContextRequest::Request(request) => *request,
                context_compaction::PreparedContextRequest::SummaryMapPending => {
                    drop(state);
                    if let Err(terminal) =
                        context_compaction::execute_summary_map_phase(self, run).await
                    {
                        let mut state = self.shared.state.lock().await;
                        if let Some(active) =
                            state.active.as_mut().filter(|active| &active.run == run)
                        {
                            active.pending_compaction = None;
                        }
                        return Err(terminal);
                    }
                    return Box::pin(self.on_calling_model(run)).await;
                }
            };
            let purpose = if active.pending_compaction.is_some() {
                nxa_core::ModelRequestPurpose::Summary
            } else {
                nxa_core::ModelRequestPurpose::Task
            };
            let summary_call = matches!(purpose, nxa_core::ModelRequestPurpose::Summary);
            // A compaction may intervene before a task retry. Its provider
            // and reasoning policy are independent of the discarded turn.
            let request = if !summary_call
                && active.pending_output_retry == Some(OutputLimitNotice::Reasoning)
            {
                request.with_reasoning_effort(nxa_core::ReasoningEffort::Low)
            } else {
                request
            };
            let context_settings = if summary_call {
                active.summary_context_management()
            } else {
                active.context_management
            };
            let source_results: HashMap<CallId, &str> = active
                .conversation
                .iter()
                .filter_map(|item| match item {
                    ModelContextItem::ToolResult { call, outcome, .. } => {
                        Some((call.clone(), outcome.content()))
                    }
                    _ => None,
                })
                .collect();
            let projected_tool_outputs = request
                .conversation()
                .iter()
                .filter(|item| match item {
                    ModelContextItem::ToolResult { call, outcome, .. } => {
                        source_results.get(call).is_some_and(|source| {
                            *source != outcome.content()
                                && outcome.content().contains("nxa model-context projection")
                        })
                    }
                    _ => false,
                })
                .count();
            let window = context_settings.window.map(|window| window.tokens());
            let max_output_tokens = request.max_output_tokens();
            let estimator = if active.pending_compaction.is_some() {
                &active.summary_token_estimator
            } else {
                &active.token_estimator
            };
            let raw_estimated_input_tokens = Some(estimator.raw_estimate(&request));
            let estimated_input_tokens = Some(estimator.estimate(&request));
            let estimate_scale_millis = estimator.scale_millis();
            context_compaction::diagnose_budget(
                &self.shared,
                active,
                &request,
                "dispatch",
                purpose,
            );
            active.last_usage = None;
            active.published_usage = None;
            let started_payload = EventPayload::ModelRequestStarted {
                turn: turn.clone(),
                purpose,
                estimated_input_tokens,
                raw_estimated_input_tokens,
                estimate_scale_millis,
                context_window_tokens: window,
                context_trigger_percent: context_settings.policy.trigger_percent(),
                context_target_percent: context_settings.policy.target_percent(),
                compaction_strategy: context_settings.policy.strategy(),
                max_output_tokens,
                projected_tool_outputs,
            };
            let outcome = emit_control(&self.shared, active, run, started_payload.clone());
            apply_control_outcome(active, outcome);
            if let Some(outcome) = active.terminal {
                return Err(Terminal {
                    outcome,
                    error: active.terminal_error.clone(),
                });
            }
            let context = ProviderContext::new(active.started.elapsed(), active.cancelled, None)
                .with_control(active.token.clone(), active.deadline);
            let context = if active.command_follow_up {
                context.with_single_attempt()
            } else {
                context
            };
            (
                request,
                context,
                turn,
                active.deadline,
                started_payload,
                summary_call,
            )
        };
        let (wake, token) = {
            let state = self.shared.state.lock().await;
            match state.active.as_ref().filter(|active| &active.run == run) {
                Some(active) => (active.wake.clone(), active.token.clone()),
                None => return Err(Terminal::cancelled()),
            }
        };
        loop {
            if let Some(terminal) = self.active_terminal(run).await {
                return Err(terminal);
            }
            if token.is_cancelled() {
                return Err(Terminal::cancelled());
            }
            if StdInstant::now() >= deadline {
                return Err(Terminal::limit(
                    "run duration exhausted while awaiting provider",
                ));
            }
            self.gate(run, HookPoint::BeforeModelRequest, None).await?;
            if !self.authorized() {
                return Err(Terminal::refused());
            }
            let provider = self.provider().clone();
            let incremental = if summary_call {
                !provider.supports_native_compaction()
                    && provider.supports_incremental_summary_streaming()
            } else {
                provider.supports_incremental_streaming()
            };
            let (stream_tx, mut stream_rx) =
                mpsc::channel::<(ProviderEvent, OwnedSemaphorePermit)>(PROVISIONAL_STREAM_CAPACITY);
            let stream_overflow = Arc::new(AtomicBool::new(false));
            let producer_overflow = stream_overflow.clone();
            let producer_token = token.clone();
            let stream_bytes = Arc::new(Semaphore::new(PROVISIONAL_STREAM_BYTE_CAPACITY));
            let producer_bytes = stream_bytes.clone();
            let executor = tokio::runtime::Handle::current();
            let worker_context = context.clone();
            let mut worker_request = request.clone();
            // The blocking pool may queue work. Select optional data only
            // once the worker owns the attempt, after any queue delay.
            let source = self
                .context_source
                .clone()
                .filter(|_| !summary_call && request.continuation().is_none())
                .map(|source| (self.shared.clone(), source));
            // Started describes the prepared request. The worker selects fresh
            // contributions per attempt, so usage must use its actual input.
            let projected_raw = source.as_ref().map(|_| Arc::new(AtomicU64::new(0)));
            let worker_raw = projected_raw.clone();
            let authority = self.authority.clone();
            let mut handle = tokio::task::spawn_blocking(move || {
                if let (Some((shared, source)), Some(worker_raw)) = (source, worker_raw) {
                    let state = shared.state.blocking_lock();
                    let Some(active) = state.active.as_ref().filter(|a| {
                        &a.run == worker_request.run() && !a.cancelled && a.terminal.is_none()
                    }) else {
                        return vec![ProviderEvent::Failed(runtime_error(
                            ErrorCategory::Cancelled,
                            "model attempt is no longer active",
                        ))];
                    };
                    let session = active.session.clone();
                    let estimator = active.token_estimator;
                    drop(state);
                    if authority.as_ref().is_some_and(|check| !check()) {
                        return vec![ProviderEvent::Failed(runtime_error(
                            ErrorCategory::PermissionDenied,
                            "model authority withdrawn",
                        ))];
                    }
                    worker_request = contributions::project(
                        &session,
                        estimator,
                        worker_request,
                        source.as_ref(),
                    );
                    worker_raw.store(estimator.raw_estimate(&worker_request), Ordering::Relaxed);
                }
                if let Err(error) = worker_context.check_active() {
                    return vec![ProviderEvent::Failed(error)];
                }
                if authority.as_ref().is_some_and(|check| !check()) {
                    return vec![ProviderEvent::Failed(runtime_error(
                        ErrorCategory::PermissionDenied,
                        "model authority withdrawn",
                    ))];
                }
                if incremental {
                    let sink = |event: ProviderEvent| {
                        if worker_context.check_active().is_err()
                            || authority.as_ref().is_some_and(|check| !check())
                        {
                            return;
                        }
                        if !matches!(
                            &event,
                            ProviderEvent::TextDelta { .. }
                                | ProviderEvent::ReasoningDelta { .. }
                                | ProviderEvent::ToolCallDelta { .. }
                                | ProviderEvent::Retrying { .. }
                        ) && !matches!(&event, ProviderEvent::Usage(usage) if usage.finality() == UsageFinality::Provisional)
                        {
                            return;
                        }
                        let bytes = provisional_event_bytes(&event);
                        if bytes > PROVISIONAL_STREAM_BYTE_CAPACITY {
                            producer_overflow.store(true, Ordering::SeqCst);
                            producer_token.cancel();
                            return;
                        }
                        // This sink runs on the blocking provider worker. Apply
                        // backpressure at both bounds instead of cancelling a
                        // valid response when the consumer briefly falls behind.
                        executor.block_on(async {
                            let Ok(permit) = producer_bytes
                                .clone()
                                .acquire_many_owned(bytes as u32)
                                .await
                            else {
                                return;
                            };
                            let _ = stream_tx.send((event, permit)).await;
                        });
                    };
                    if summary_call {
                        provider.stream_summary_with_sink(&worker_request, &worker_context, &sink)
                    } else {
                        provider.stream_with_sink(&worker_request, &worker_context, &sink)
                    }
                } else if summary_call {
                    context_compaction::dispatch_summary(
                        provider.as_ref(),
                        &worker_request,
                        &worker_context,
                        || authority.as_ref().is_none_or(|check| check()),
                    )
                } else {
                    provider.stream(&worker_request, &worker_context)
                }
            });
            let mut prefix = StreamedPrefix {
                request_cap: request.max_output_tokens(),
                ..Default::default()
            };
            let mut cancelled_first = false;
            let joined = loop {
                if self.active_terminal(run).await.is_some() {
                    break None;
                }
                if token.is_cancelled() {
                    cancelled_first = true;
                    break None;
                }
                tokio::select! {
                    biased;
                    joined = &mut handle => break Some(joined),
                    streamed = stream_rx.recv() => {
                        if let Some((event, permit)) = streamed {
                            drop(permit);
                            self.publish_provisional(run, &turn, event, &mut prefix)
                                .await;
                        }
                    }
                    () = wake.notified() => {
                        continue;
                    }
                    () = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => break None,
                }
            };
            // Wake producers waiting on either bound before joining or
            // quarantining them on cancellation/deadline. Buffered events can
            // still be drained after a successful provider join.
            stream_rx.close();
            stream_bytes.close();
            return match joined {
                Some(Ok(events)) => {
                    if let Some(terminal) = self.active_terminal(run).await {
                        return Err(terminal);
                    }
                    let mut effective_limits = self.shared.limits;
                    effective_limits.max_tool_output_bytes = self.shared.effective_output_budget;
                    let response_validated =
                        crate::protocol::validate_batch(&events, &effective_limits).is_ok();
                    if let EventPayload::ModelRequestStarted {
                        turn: started_turn,
                        purpose,
                        raw_estimated_input_tokens,
                        estimate_scale_millis,
                        ..
                    } = &started_payload
                    {
                        let projected = projected_raw
                            .as_ref()
                            .map(|raw| raw.load(Ordering::Relaxed))
                            .filter(|raw| *raw != 0);
                        if let Some(raw) = projected {
                            let mut state = self.shared.state.lock().await;
                            let Some(active) =
                                state.active.as_mut().filter(|active| &active.run == run)
                            else {
                                return Err(Terminal::cancelled());
                            };
                            active.input_estimate = raw;
                        }
                        context_compaction::record_provider_usage_telemetry(
                            &self.shared,
                            run,
                            started_turn,
                            *purpose,
                            projected.or(*raw_estimated_input_tokens),
                            *estimate_scale_millis,
                            &events,
                        );
                    }
                    self.publish_model_request_finished(run, &turn, response_validated)
                        .await;
                    // Keep request accounting, but never deliver a late result
                    // to the session after the submitting grant is withdrawn.
                    if !self.authorized() {
                        return Err(Terminal::refused());
                    }
                    if stream_overflow.load(Ordering::SeqCst) || prefix.exceeded.is_some() {
                        self.check_completed_stream_limits(
                            run,
                            &events,
                            &mut prefix,
                            stream_overflow.load(Ordering::SeqCst),
                        )
                        .await?;
                    }
                    // The join can become ready after the deadline while the
                    // deadline branch is also ready. Because the join branch is
                    // biased, do not accept the provider batch without checking
                    // the invocation's live control state again.
                    if let Err(error) = context.check_active() {
                        let mut state = self.shared.state.lock().await;
                        if let Some(active) =
                            state.active.as_mut().filter(|active| &active.run == run)
                            && active.pending_compaction.is_some()
                        {
                            context_compaction::record_summary_usage(
                                &self.shared,
                                active,
                                run,
                                &events,
                                &mut prefix,
                            );
                            if let Some(outcome) = active.terminal {
                                return Err(Terminal {
                                    outcome,
                                    error: active.terminal_error.clone(),
                                });
                            }
                            if stream_overflow.load(Ordering::SeqCst) || prefix.exceeded.is_some() {
                                return Err(Terminal::limit(
                                    "summary provider stream exceeded its bound",
                                ));
                            }
                        }
                        return Err(match error.category() {
                            ErrorCategory::Cancelled => Terminal::cancelled_with(error),
                            ErrorCategory::Timeout => {
                                Terminal::limit("run duration exhausted while awaiting provider")
                            }
                            _ => Terminal::failed(error),
                        });
                    }
                    // The join may win the race while provisional events are
                    // still buffered: drain them first so every streamed prefix
                    // publishes before the authoritative batch ingests.
                    self.drain_stream(run, &turn, &mut stream_rx, &mut prefix)
                        .await;
                    self.check_completed_stream_limits(
                        run,
                        &events,
                        &mut prefix,
                        stream_overflow.load(Ordering::SeqCst),
                    )
                    .await?;
                    self.review(
                        run,
                        HookPoint::AfterModelResponse,
                        None,
                        HookReview::Model {
                            validated: response_validated,
                            failed: matches!(events.last(), Some(ProviderEvent::Failed(_))),
                        },
                    )
                    .await?;
                    if !self.authorized() {
                        return Err(Terminal::refused());
                    }
                    // Only joined access failures may replay this prepared
                    // request. Task output must be absent; summary text is
                    // private staging and can be discarded without replaying
                    // client-visible text or admitting any proposed tool call.
                    let adapter_reported_retry = adapter_reported_retry(&events, &prefix);
                    let replayed_without_output = events.len() == 1 && prefix.event_count == 0;
                    if response_validated
                        && !context.single_attempt()
                        && let Some(ProviderEvent::Failed(error)) = events.last()
                        && provider_access_failure(error)
                    {
                        let (summary, recovery_attempts) = {
                            let mut state = self.shared.state.lock().await;
                            let active = state
                                .active
                                .as_mut()
                                .filter(|active| &active.run == run)
                                .ok_or_else(Terminal::cancelled)?;
                            let summary = if active.pending_compaction.is_some() {
                                context_compaction::record_summary_usage(
                                    &self.shared,
                                    active,
                                    run,
                                    &events,
                                    &mut prefix,
                                );
                                if let Some(outcome) = active.terminal {
                                    return Err(Terminal {
                                        outcome,
                                        error: active.terminal_error.clone(),
                                    });
                                }
                                true
                            } else {
                                false
                            };
                            (summary, active.access_failure_attempts)
                        };
                        if provider_recovery_allowed(
                            summary,
                            adapter_reported_retry,
                            recovery_attempts,
                            replayed_without_output,
                        ) {
                            self.wait_provider_recovery(run, &turn, error).await?;
                            let mut state = self.shared.state.lock().await;
                            let active = state
                                .active
                                .as_mut()
                                .filter(|active| &active.run == run)
                                .ok_or_else(Terminal::cancelled)?;
                            if active.cancelled || token.is_cancelled() {
                                return Err(Terminal::cancelled());
                            }
                            if StdInstant::now() >= deadline {
                                return Err(Terminal::limit(
                                    "run duration exhausted while recovering provider access",
                                ));
                            }
                            if let Some(stage) = active.pending_compaction.as_mut() {
                                stage.summary_retry_count =
                                    stage.summary_retry_count.saturating_add(1);
                            }
                            let turn_n = active.turn_seq;
                            active.turn_seq += 1;
                            turn = TurnId::new(format!(
                                "t{:x}-{}-{turn_n}",
                                self.shared.incarnation, active.run_n
                            ))
                            .map_err(|_| Terminal::failed_internal("turn identity is invalid"))?;
                            request = request.with_turn(turn.clone());
                            // Usage belongs to an invocation, not its replacement.
                            active.last_usage = None;
                            active.published_usage = None;
                            if let EventPayload::ModelRequestStarted { turn: identity, .. } =
                                &mut started_payload
                            {
                                *identity = turn.clone();
                            }
                            let outcome =
                                emit_control(&self.shared, active, run, started_payload.clone());
                            apply_control_outcome(active, outcome);
                            continue;
                        }
                    }
                    let result = self
                        .ingest_model_batch(run, &turn, events, &mut prefix)
                        .await;
                    if let Err(error) = self
                        .persist_pending_source(run, StoreWait::CancelAware)
                        .await
                    {
                        let mut state = self.shared.state.lock().await;
                        if let Some(active) =
                            state.active.as_mut().filter(|active| &active.run == run)
                        {
                            active.persistence_error = Some(error.clone());
                        }
                        return Err(Terminal::failed(error));
                    }
                    if !self.hooks.is_empty()
                        && result
                            .as_ref()
                            .is_err_and(|t| t.outcome == RunOutcome::Completed)
                    {
                        self.review(
                            run,
                            HookPoint::AfterTurnResult,
                            None,
                            HookReview::Turn {
                                requests_tools: false,
                            },
                        )
                        .await?;
                        self.review(
                            run,
                            HookPoint::AfterTaskResult,
                            None,
                            HookReview::Task(RunOutcome::Completed),
                        )
                        .await?;
                        self.gate(run, HookPoint::BeforeRunCompletion, None).await?;
                        let mut state = self.shared.state.lock().await;
                        let active = state
                            .active
                            .as_mut()
                            .filter(|a| &a.run == run)
                            .ok_or_else(Terminal::cancelled)?;
                        if active.hook_turns > 0
                            && active.continuation.is_none()
                            && !active.child_follow_up
                            && !active.command_follow_up
                            && self
                                .shared
                                .limits
                                .check_model_turns(active.turns_used)
                                .is_ok()
                        {
                            active.hook_turns -= 1;
                            active.response_recovery_note = Some(
                                "A bounded host review requested another pass on the existing task. No additional permissions were granted.",
                            );
                            return Ok(RunState::Preparing);
                        }
                    }
                    if matches!(&result, Ok(RunState::ValidatingTools)) {
                        self.review(
                            run,
                            HookPoint::AfterTurnResult,
                            None,
                            HookReview::Turn {
                                requests_tools: true,
                            },
                        )
                        .await?;
                        self.gate(run, HookPoint::BeforeContextCompaction, None)
                            .await?;
                        let reduction = {
                            let mut state = self.shared.state.lock().await;
                            let Some(active) =
                                state.active.as_mut().filter(|active| &active.run == run)
                            else {
                                return Err(Terminal::cancelled());
                            };
                            match compact_live_context(&self.shared, active) {
                                Ok(reduction) => reduction,
                                Err(_)
                                    if context_compaction::byte_projection_deferred(
                                        &self.shared,
                                        active,
                                    ) =>
                                {
                                    None
                                }
                                Err(terminal) => return Err(terminal),
                            }
                        };
                        if let Some(reduction) = reduction {
                            let mut state = self.shared.state.lock().await;
                            if let Some(active) =
                                state.active.as_mut().filter(|active| &active.run == run)
                            {
                                publish_context_reduction(&self.shared, active, run, reduction);
                            }
                        }
                    }
                    result
                }
                Some(Err(join)) => {
                    let message = if join.is_panic() {
                        "provider worker panicked"
                    } else {
                        "provider worker ended without a result"
                    };
                    Err(Terminal::failed_internal(message))
                }
                None => {
                    if stream_overflow.load(Ordering::SeqCst) || prefix.exceeded.is_some() {
                        // The runtime already stopped accepting this response
                        // and requested cancellation, so a cooperative worker
                        // returns promptly once it observes the token. Give it
                        // a bounded chance to exit before publishing the
                        // terminal; only a worker that stays blocked is kept
                        // as an admission-blocking quarantine. No state lock is
                        // held while waiting.
                        if tokio::time::timeout(PROVIDER_EXIT_GRACE, &mut handle)
                            .await
                            .is_err()
                        {
                            self.quarantine_provider(run, handle).await;
                        }
                        return Err(Terminal::limit(
                            prefix
                                .exceeded
                                .unwrap_or("provisional provider event exceeded its byte bound"),
                        ));
                    }
                    let forced = {
                        let state = self.shared.state.lock().await;
                        state
                            .active
                            .as_ref()
                            .filter(|active| &active.run == run)
                            .and_then(|active| {
                                active.terminal.map(|outcome| Terminal {
                                    outcome,
                                    error: active.terminal_error.clone(),
                                })
                            })
                    };
                    if let Some(forced) = forced {
                        self.quarantine_provider(run, handle).await;
                        return Err(forced);
                    }
                    let cancelled = cancelled_first || token.is_cancelled() || {
                        let state = self.shared.state.lock().await;
                        state
                            .active
                            .as_ref()
                            .filter(|active| &active.run == run)
                            .is_some_and(|active| active.cancelled)
                    };
                    // Prompt logical terminal: the blocked worker stays owned
                    // (quarantined) until it actually terminates.
                    self.quarantine_provider(run, handle).await;
                    if cancelled {
                        Err(Terminal::cancelled_with(runtime_error(
                            ErrorCategory::Cancelled,
                            "run cancelled while provider termination was unconfirmed",
                        )))
                    } else {
                        Err(Terminal::limit(
                            "run duration exhausted while awaiting provider",
                        ))
                    }
                }
            };
        }
    }
    pub(super) async fn deliver_steering(&self, run: &RunId) -> Result<(), Terminal> {
        let deliveries = {
            let mut state = self.shared.state.lock().await;
            if !self.authorized() {
                return Err(Terminal::refused());
            }
            let Some(active) = state.active.as_mut().filter(|active| &active.run == run) else {
                return Ok(());
            };
            let idle = active.steering.is_empty() && !active.explorations.has_steering();
            #[cfg(all(unix, feature = "session-tasks-internal"))]
            let idle = idle && !matches!(self.shared.commands.get(), Some(Some(_)));
            if active.continuation.is_some()
                || idle
                || active.terminal.is_some()
                || active.token.is_cancelled()
                || StdInstant::now() >= active.deadline
                || self
                    .shared
                    .limits
                    .check_model_turns(active.turns_used)
                    .is_err()
            {
                return Ok(());
            }
            let mut deliveries = Vec::new();
            for (request, item, receipt) in std::mem::take(&mut active.steering) {
                if !receipt.consume() {
                    continue;
                }
                let ModelContextItem::UserText(text) = &item else {
                    unreachable!()
                };
                deliveries.push(EventPayload::UserSteered {
                    request,
                    text: text.as_str().to_owned(),
                });
                active.conversation.push(item);
            }
            let conversation = &mut active.conversation;
            let mut bytes = conversation
                .iter()
                .map(ModelContextItem::payload_bytes)
                .sum::<usize>()
                .saturating_add(active.instruction_bytes)
                .saturating_add(active.context_note_bytes);
            let mut accept = |result: nxa_core::provider::ChildCompletion| {
                let item = ModelContextItem::ChildCompletion(result.clone());
                let next = bytes.saturating_add(item.payload_bytes());
                if conversation.len() >= self.shared.context_items_bound
                    || next > active.context_management.max_conversation_bytes()
                {
                    return false;
                }
                bytes = next;
                conversation.push(item);
                deliveries.push(EventPayload::ChildDelivered(result));
                true
            };
            active.explorations.steer(run, &mut accept);
            #[cfg(all(unix, feature = "session-tasks-internal"))]
            if let Some(Some(commands)) = self.shared.commands.get() {
                commands.steer(run, StdInstant::now(), accept);
            }
            deliveries
        };
        if deliveries.is_empty() {
            return Ok(());
        }
        // Do not replay inputs whose durable append has an uncertain outcome.
        self.persist_pending_source(run, StoreWait::CancelAware)
            .await
            .map_err(Terminal::failed)?;
        let mut state = self.shared.state.lock().await;
        if let Some(active) = state.active.as_mut().filter(|active| &active.run == run) {
            for payload in deliveries {
                if !self.authorized() {
                    return Err(Terminal::refused());
                }
                let result = emit_control(&self.shared, active, run, payload);
                apply_required_control_outcome(active, result);
            }
        }
        Ok(())
    }
    pub(super) async fn wait_provider_recovery(
        &self,
        run: &RunId,
        turn: &TurnId,
        error: &AgentError,
    ) -> Result<(), Terminal> {
        let category = error.category();
        let (token, wake, deadline, context, attempt, delay, retry_at) = {
            let mut state = self.shared.state.lock().await;
            let active = state
                .active
                .as_mut()
                .filter(|active| &active.run == run)
                .ok_or_else(Terminal::cancelled)?;
            if let Some(outcome) = active.terminal {
                return Err(Terminal {
                    outcome,
                    error: active.terminal_error.clone(),
                });
            }
            if active.cancelled || active.token.is_cancelled() {
                return Err(Terminal::cancelled());
            }
            let now = StdInstant::now();
            if now >= active.deadline {
                return Err(Terminal::limit(
                    "run duration exhausted while recovering provider access",
                ));
            }
            let attempt = active.access_failure_attempts;
            let mut delay = provider_recovery_delay(attempt);
            if let Some(seconds) = error
                .correlation()
                .iter()
                .find(|(key, _)| key == "retry_after_seconds")
                .and_then(|(_, value)| value.parse::<u64>().ok())
            {
                delay = delay.max(Duration::from_secs(seconds));
            }
            if delay >= active.deadline.duration_since(now) {
                return Err(Terminal::failed(error.clone()));
            }
            let context = ProviderContext::new(active.started.elapsed(), false, None)
                .with_control(active.token.clone(), active.deadline);
            active.access_failure_attempts = attempt.saturating_add(1);
            if active.pending_compaction.is_none() {
                let outcome = emit_control(
                    &self.shared,
                    active,
                    run,
                    EventPayload::ModelRequestRetrying {
                        turn: turn.clone(),
                        attempt: u32::try_from(attempt).unwrap_or(u32::MAX).saturating_add(1),
                        max_attempts: u32::try_from(MAX_PROVIDER_RECOVERY_ATTEMPTS)
                            .unwrap_or(u32::MAX)
                            .saturating_add(1),
                        delay_seconds: delay.as_secs(),
                        category,
                    },
                );
                apply_control_outcome(active, outcome);
            }
            (
                active.token.clone(),
                active.wake.clone(),
                active.deadline,
                context,
                attempt,
                delay,
                tokio::time::Instant::from_std(now + delay),
            )
        };
        let check = || {
            context
                .check_active()
                .map_err(|error| match error.category() {
                    ErrorCategory::Cancelled => Terminal::cancelled_with(error),
                    ErrorCategory::Timeout => {
                        Terminal::limit("run duration exhausted while recovering provider access")
                    }
                    _ => Terminal::failed(error),
                })
        };
        let phase = error
            .correlation()
            .iter()
            .find(|(key, _)| key == "phase")
            .map_or("none", |(_, value)| value.as_str());
        let http_status = error
            .correlation()
            .iter()
            .find(|(key, _)| key == "http_status")
            .map_or("none", |(_, value)| value.as_str());
        self.shared.diagnostic(format_args!(
            "nxa-runtime: provider access recovery run={} turn={} attempt={}/{} delay_seconds={} error_category={category:?} phase={phase} http_status={http_status} message={}",
            run.as_str(),
            turn.as_str(),
            attempt.saturating_add(1),
            MAX_PROVIDER_RECOVERY_ATTEMPTS.saturating_add(1),
            delay.as_secs(),
            error.message(),
        ));
        loop {
            if let Some(terminal) = self.active_terminal(run).await {
                return Err(terminal);
            }
            if token.is_cancelled() {
                return Err(Terminal::cancelled());
            }
            tokio::select! {
                biased;
                () = wake.notified() => { check()?; }
                () = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {
                    return Err(Terminal::limit("run duration exhausted while recovering provider access"));
                }
                () = tokio::time::sleep_until(retry_at) => break,
            }
        }
        if let Some(terminal) = self.active_terminal(run).await {
            return Err(terminal);
        }
        check()
    }
    pub(super) async fn active_terminal(&self, run: &RunId) -> Option<Terminal> {
        let state = self.shared.state.lock().await;
        state
            .active
            .as_ref()
            .filter(|active| &active.run == run)
            .and_then(|active| {
                active.terminal.map(|outcome| Terminal {
                    outcome,
                    error: active.terminal_error.clone(),
                })
            })
    }
    pub(super) async fn publish_model_request_finished(
        &self,
        run: &RunId,
        turn: &TurnId,
        response_validated: bool,
    ) {
        let mut state = self.shared.state.lock().await;
        if let Some(active) = state.active.as_mut().filter(|active| &active.run == run) {
            let outcome = emit_control(
                &self.shared,
                active,
                run,
                EventPayload::ModelRequestFinished {
                    turn: turn.clone(),
                    response_validated,
                },
            );
            apply_control_outcome(active, outcome);
        }
    }
    /// Account an available summary batch even when draining its provisional
    /// prefixes exhausted a stream bound. Limit handling never commits memory.
    pub(super) async fn check_completed_stream_limits(
        &self,
        run: &RunId,
        events: &[ProviderEvent],
        prefix: &mut StreamedPrefix,
        overflow: bool,
    ) -> Result<(), Terminal> {
        let message = if overflow {
            "provisional provider event exceeded its byte bound"
        } else if let Some(reason) = prefix.exceeded {
            reason
        } else {
            return Ok(());
        };
        let mut state = self.shared.state.lock().await;
        if let Some(active) = state.active.as_mut().filter(|active| &active.run == run)
            && active.pending_compaction.is_some()
        {
            context_compaction::record_summary_usage(&self.shared, active, run, events, prefix);
            if let Some(outcome) = active.terminal {
                return Err(Terminal {
                    outcome,
                    error: active.terminal_error.clone(),
                });
            }
        }
        Err(Terminal::limit(message))
    }
}

/// Provider access classification is deliberately narrower than a blanket
/// retry of protocol/internal errors. Access failures must opt in; local
/// input, credential-safety, integrity, and resource failures stay terminal.
pub(super) fn provider_access_failure(error: &AgentError) -> bool {
    matches!(
        error.category(),
        ErrorCategory::Authentication
            | ErrorCategory::PermissionDenied
            | ErrorCategory::RateLimited
            | ErrorCategory::Timeout
            | ErrorCategory::Protocol
    ) && error.retry() != nxa_core::RetryGuidance::DoNotRetry
}
/// Whether one fresh-turn recovery may start. Summary requests and replayed
/// failures without provisional output can recover; a request whose adapter
/// already published retry progress must not, because that adapter exhausted
/// its own bounded schedule and another runtime turn would repeat it.
pub(super) fn provider_recovery_allowed(
    summary: bool,
    adapter_reported_retry: bool,
    attempts: usize,
    replayed_without_output: bool,
) -> bool {
    !adapter_reported_retry
        && attempts < MAX_PROVIDER_RECOVERY_ATTEMPTS
        && (summary || replayed_without_output)
}
/// A retry notice is adapter-owned progress, whether it arrived through the
/// streaming sink or in the returned batch.
pub(super) fn adapter_reported_retry(events: &[ProviderEvent], prefix: &StreamedPrefix) -> bool {
    prefix.retry_reported
        || events
            .iter()
            .any(|event| matches!(event, ProviderEvent::Retrying { .. }))
}
pub(super) fn provider_recovery_delay(attempt: usize) -> Duration {
    Duration::from_secs([1, 2, 5, 10, 30, 60][attempt.min(5)])
}
pub(super) fn compact_live_context(
    shared: &Shared,
    active: &mut ActiveRun,
) -> Result<Option<ContextReduction>, Terminal> {
    compact_context_with_archive(
        active,
        shared.context_items_bound,
        source_is_archived(shared, active),
    )
}
#[cfg(test)]
pub(super) fn compact_context(
    active: &mut ActiveRun,
    bound: usize,
) -> Result<Option<ContextReduction>, Terminal> {
    compact_context_with_archive(active, bound, false)
}
/// Bounds retained context after accepting a turn/result as well as before
/// dispatch. A single bounded batch can transiently exceed the byte budget.
pub(super) fn compact_context_with_archive(
    active: &mut ActiveRun,
    bound: usize,
    archived: bool,
) -> Result<Option<ContextReduction>, Terminal> {
    // Stage reductions so a context that ultimately cannot fit is not left
    // partially altered before its explicit limit terminal.
    let items = &active.conversation;
    let memory_items = usize::from(active.derived_memory.is_some());
    let item_bound = bound.saturating_sub(memory_items);
    let bytes = conversation_bytes(items)
        .saturating_add(active.instruction_bytes)
        .saturating_add(active.context_note_bytes)
        .saturating_add(context_compaction::projection_overhead(
            active,
            &active.context_note,
        ));
    let max_context_bytes = active.context_management.max_conversation_bytes();
    let notice_count = items.iter().filter(|item| is_context_notice(item)).count();
    if items.len() <= item_bound && bytes <= max_context_bytes && notice_count <= 1 {
        return Ok(None);
    }
    // No adapter contract currently establishes that opaque continuation
    // remains valid after transcript reduction. Never discard it or guess.
    if active.continuation.is_some() {
        return Err(context_limit(active, bound));
    }

    let note = if active.context_note.is_empty() {
        CONTEXT_NOTICE_TEXT
    } else {
        active.context_note.as_str()
    };
    let note_bytes = runtime_note_bytes(note, active.instruction_bytes > 0);
    let reserved_bytes = active
        .instruction_bytes
        .saturating_add(note_bytes)
        .saturating_add(context_compaction::projection_overhead(active, note));
    let projection = bounded_context_projection(
        items,
        active.history_len,
        ContextBounds {
            max_items: bound,
            max_bytes: max_context_bytes,
            reserved_items: memory_items,
            reserved_bytes,
        },
        archived,
    )
    .ok_or_else(|| context_limit(active, bound))?;

    active.conversation = projection.items;
    // All original items have been archived before any context projection.
    // The cursor is an index in this new view, not the archival sequence.
    active.source_cursor = active.conversation.len();
    active.history_len = projection.history_len;
    if projection.removed_items > 0 {
        active.context_note = note.to_owned();
        active.context_note_bytes = note_bytes;
    }
    Ok(Some(ContextReduction {
        method: nxa_core::ContextReductionMethod::BoundedHistory,
        removed_items: projection.removed_items,
        retained_items: active.conversation.len() + memory_items,
        retained_bytes: conversation_bytes(&active.conversation)
            .saturating_add(active.instruction_bytes)
            .saturating_add(active.context_note_bytes)
            .saturating_add(context_compaction::projection_overhead(
                active,
                &active.context_note,
            )),
    }))
}
pub(super) fn bounded_context_projection(
    items: &[ModelContextItem],
    history_len: usize,
    bounds: ContextBounds,
    archived: bool,
) -> Option<nxa_context::BoundedProjection> {
    if let Some(projection) = project_bounded_history(items, history_len, bounds) {
        return Some(projection);
    }
    if archived
        && conversation_bytes(items).saturating_add(bounds.reserved_bytes) > bounds.max_bytes
    {
        for preserve_latest in [true, false] {
            let previews = project_archived_outputs(items, preserve_latest).ok()?;
            if let Some(projection) = project_bounded_history(&previews, history_len, bounds) {
                return Some(projection);
            }
        }
    }
    None
}
#[cfg(test)]
pub(super) fn context_notice_item() -> Result<ModelContextItem, Terminal> {
    ModelContextItem::assistant_text(CONTEXT_NOTICE_ITEM_KEY, CONTEXT_NOTICE_TEXT)
        .map_err(Terminal::failed)
}
pub(super) fn conversation_bytes(items: &[ModelContextItem]) -> usize {
    items.iter().fold(0usize, |total, item| {
        total.saturating_add(item.context_budget_bytes())
    })
}
pub(super) fn context_limit(active: &ActiveRun, bound: usize) -> Terminal {
    // Only numeric state enters diagnostics, never transcript or opaque data.
    Terminal {
        outcome: RunOutcome::LimitReached,
        error: Some(AgentError::new(
            ErrorCategory::ResourceLimit,
            format!(
                "context budget exhausted: items={} max_items={} bytes={} max_bytes={} continuation={}",
                active.conversation.len(),
                bound,
                conversation_bytes(&active.conversation)
                    .saturating_add(active.instruction_bytes)
                    .saturating_add(active.context_note_bytes),
                active.context_management.max_conversation_bytes(),
                u8::from(active.continuation.is_some()),
            ),
            RetryGuidance::DoNotRetry,
        )
        .expect("numeric context diagnostic is safe")),
    }
}
