use super::*;

impl Runtime {
    pub(super) async fn set_terminal(
        &self,
        run: &RunId,
        outcome: RunOutcome,
        error: Option<AgentError>,
    ) {
        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return;
        };
        if &active.run != run {
            return;
        }
        active.explorations.cancel_edits();
        if active.cancelled {
            active.terminal = Some(RunOutcome::Cancelled);
            active.terminal_error = error
                .filter(|error| error.category() == ErrorCategory::Cancelled)
                .or_else(|| {
                    active
                        .terminal_error
                        .take()
                        .filter(|error| error.category() == ErrorCategory::Cancelled)
                });
            return;
        }
        if active.terminal.is_some() {
            return;
        }
        active.terminal = Some(outcome);
        active.terminal_error = error;
    }
    pub(super) async fn take_terminal(&self, run: &RunId) -> (RunOutcome, Option<AgentError>) {
        let state = self.shared.state.lock().await;
        match state.active.as_ref() {
            Some(active) if &active.run == run && active.cancelled => (
                RunOutcome::Cancelled,
                active
                    .terminal_error
                    .clone()
                    .filter(|error| error.category() == ErrorCategory::Cancelled),
            ),
            Some(active) if &active.run == run => (
                active.terminal.unwrap_or(RunOutcome::Cancelled),
                active.terminal_error.clone(),
            ),
            _ => (RunOutcome::Cancelled, None),
        }
    }
    pub(super) async fn publish_control(
        &self,
        run: &RunId,
        payload: EventPayload,
    ) -> Result<(), Terminal> {
        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return Err(Terminal::cancelled());
        };
        if &active.run != run {
            return Err(Terminal::cancelled());
        }
        let delivery = emit_control(&self.shared, active, run, payload);
        apply_control_outcome(active, delivery);
        if delivery == ControlOutcome::Exhausted {
            return Err(Terminal::limit("control event budget exhausted"));
        }
        Ok(())
    }
    pub(super) async fn finish_run(
        &self,
        run: &RunId,
        outcome: RunOutcome,
        error: Option<AgentError>,
    ) {
        let mut state = self.shared.state.lock().await;
        let Some(mut active) = state.active.take() else {
            return;
        };
        if active.run != *run || active.finished_sent {
            state.active = Some(active);
            return;
        }
        let cleanup_session = active.session.clone();
        if let Some((turn, handle)) = context_compaction::finish_background_summary(&mut active) {
            let outcome = emit_control(
                &self.shared,
                &mut active,
                run,
                EventPayload::ModelRequestFinished {
                    turn,
                    response_validated: false,
                },
            );
            apply_control_outcome(&mut active, outcome);
            if let Some(handle) = handle {
                let quarantine_id = state.quarantine(run);
                let shared = self.shared.clone();
                tokio::spawn(async move {
                    let _ = handle.await;
                    shared.state.lock().await.release_quarantine(quarantine_id);
                    shared.terminal_changed.notify_waiters();
                });
            }
        }
        // Only explicit user cancellation dominates terminal arbitration.
        // Internal token cancellation (e.g. stream overflow) retains its cause.
        let (outcome, error) = if active.cancelled {
            (
                RunOutcome::Cancelled,
                error
                    .filter(|error| error.category() == ErrorCategory::Cancelled)
                    .or_else(|| {
                        active
                            .terminal_error
                            .clone()
                            .filter(|error| error.category() == ErrorCategory::Cancelled)
                    }),
            )
        } else if active.authority_withdrawn {
            (
                active.terminal.unwrap_or(RunOutcome::Refused),
                active.terminal_error.clone(),
            )
        } else {
            (outcome, error)
        };
        #[cfg(all(unix, feature = "session-tasks-internal"))]
        if let Some(Some(commands)) = self.shared.commands.get() {
            commands.finish_parent(run, outcome == RunOutcome::Completed);
        }
        if outcome != RunOutcome::Completed {
            // Session command workers retain the originating dispatch token.
            #[cfg(all(unix, feature = "session-tasks-internal"))]
            if self.shared.commands.get().is_some() {
                active.token.cancel();
            }
            active.explorations.cancel_all();
        } else {
            active.explorations.cancel_edits();
        }
        if let Some((call, decided)) = active.outcome_slot.take() {
            let dispatched = active
                .current
                .as_ref()
                .is_some_and(|current| current.dispatched && current.call.call() == &call);
            let decided = if dispatched && !self.authorized() {
                withheld_outcome(&decided)
            } else {
                decided
            };
            if dispatched
                && !active.conversation.iter().any(|item| {
                    matches!(item, ModelContextItem::ToolResult { call: recorded, .. } if recorded == &call)
                })
                && let Some(current) = active.current.as_ref()
            {
                match ModelContextItem::tool_result(
                    call.clone(),
                    current.item_key.clone(),
                    current.provider_ref.clone(),
                    current.call.tool().clone(),
                    decided.clone(),
                ) {
                    Ok(result) => active.conversation.push(result),
                    Err(_) => state.history_safety_exhausted = true,
                }
            }
            active.outcomes.push(OutcomeSummary {
                call: call.clone(),
                status: decided.status(),
                effect: decided.effect(),
                evidence: decided.evidence(),
            });
            let cleanup_review = HookReview::Tool {
                status: decided.status(),
                effect: decided.effect(),
                evidence: decided.evidence(),
            };
            let cleanup_call = active
                .current
                .as_ref()
                .filter(|current| current.call.call() == &call)
                .map(|current| current.call.clone());
            emit_control(
                &self.shared,
                &mut active,
                run,
                EventPayload::ToolFinished(ToolFinishedInfo {
                    call,
                    outcome: decided,
                }),
            );
            self.observe_cleanup(
                &cleanup_session,
                run,
                HookPoint::ToolCleanup,
                cleanup_call.as_ref(),
                cleanup_review,
            );
        }
        // Defensive: a supervised driver failure can end the run while a
        // call was admitted but no outcome was recorded. The honest record
        // is an unknown cancellation, never a fabricated success.
        let mut unrecorded_current_call = false;
        if let Some(current) = active.current.take() {
            let cleanup_call = current.call.clone();
            let call = current.call.call().clone();
            if current.dispatched {
                active.dispatched_calls.insert(call.clone());
            }
            if !active.outcomes.iter().any(|summary| summary.call == call) {
                unrecorded_current_call = current.dispatched;
                let decided = cancelled_outcome("run ended before the tool outcome was recorded");
                active.outcomes.push(OutcomeSummary {
                    call: call.clone(),
                    status: decided.status(),
                    effect: decided.effect(),
                    evidence: decided.evidence(),
                });
                let cleanup_review = HookReview::Tool {
                    status: decided.status(),
                    effect: decided.effect(),
                    evidence: decided.evidence(),
                };
                emit_control(
                    &self.shared,
                    &mut active,
                    run,
                    EventPayload::ToolFinished(ToolFinishedInfo {
                        call,
                        outcome: decided,
                    }),
                );
                self.observe_cleanup(
                    &cleanup_session,
                    run,
                    HookPoint::ToolCleanup,
                    Some(&cleanup_call),
                    cleanup_review,
                );
            }
        }
        let persistence_error = active.persistence_error.clone();
        let persistence = if persistence_error.is_some() {
            PersistenceState::SaveFailed
        } else if self.shared.session_store.is_some() {
            PersistenceState::Saved
        } else {
            PersistenceState::Ephemeral
        };
        let mut finished = RunFinished::new(outcome, persistence, persistence_error)
            .expect("terminal persistence record builds");
        finished.session_size_warning = active.session_size_warning;
        let finished = match error.clone() {
            Some(error) => finished.with_error(error),
            None => finished,
        };
        let delivery = emit_control(
            &self.shared,
            &mut active,
            run,
            EventPayload::RunFinished(finished),
        );
        let terminal_delivered = delivery == ControlOutcome::Sent;
        let delivery_closed =
            delivery == ControlOutcome::Closed || self.shared.control_closed.load(Ordering::SeqCst);
        let delivery_truncated = delivery_closed || delivery == ControlOutcome::Exhausted;
        self.observe_cleanup(
            &cleanup_session,
            run,
            HookPoint::RunCleanup,
            None,
            HookReview::Entry,
        );
        self.shared.diagnostic(format_args!(
            "nxa-runtime: run finished run={} outcome={outcome:?} error_category={:?} source_persistence={persistence:?} adapter={} turns={} calls={} elapsed_ms={} output_limit_recovery_used={} data_dropped={} terminal_delivery={delivery:?}",
            run.as_str(),
            error.as_ref().map(AgentError::category),
            self.provider().adapter_identity(),
            active.turns_used,
            active.calls_used,
            active.started.elapsed().as_millis(),
            active.output_limit_recovery_used,
            active.data_dropped,
        ));
        if delivery_closed {
            let mut outbox = self.shared.outbox.lock().expect("control outbox readable");
            let discarded_bytes = outbox.iter().map(control_event_bytes).sum::<usize>();
            let discarded_events = outbox.len();
            outbox.clear();
            self.shared
                .outbox_bytes
                .fetch_sub(discarded_bytes, Ordering::SeqCst);
            self.shared
                .outbox_events
                .fetch_sub(discarded_events, Ordering::SeqCst);
        }
        active.finished_sent = true;
        active.phase = RunState::Finished;
        // Even an uncommitted run can have executed a tool whose effects are
        // unknown. Without durable outcome history, fail closed for this
        // runtime rather than letting a later task repeat the action blindly.
        let has_uncertain_outcome = active
            .outcomes
            .iter()
            .any(|outcome| !outcome_summary_is_certain(outcome));
        let has_uncertain_result = active.conversation[active.history_len..]
            .iter()
            .any(|item| {
                matches!(item, ModelContextItem::ToolResult { call, outcome, .. }
                if active.dispatched_calls.contains(call)
                    && (outcome.effect() == EffectState::Unknown
                        || outcome.evidence() == Evidence::Uncertain))
            });
        let has_projected_evidence = active.conversation[active.history_len..]
            .iter()
            .any(is_retained_evidence);
        let preserve_uncertain_exchange = has_projected_evidence
            || (has_uncertain_outcome && (has_uncertain_result || unrecorded_current_call));
        if unrecorded_current_call {
            // The tool may have been dispatched, but no result was recorded;
            // there is no complete exchange to carry forward safely.
            state.history_safety_exhausted = true;
        }
        // Failed/cancelled/limited runs are not committed: their partial
        // calls or provisional text must never contaminate the next request.
        // The exception is a narrowly retained exchange containing an
        // uncertain tool effect: it is required evidence against blind retry.
        if outcome == RunOutcome::Completed || preserve_uncertain_exchange {
            let mut items = if outcome == RunOutcome::Completed {
                active.conversation.clone()
            } else {
                active.conversation[active.history_len..].to_vec()
            };
            if outcome != RunOutcome::Completed {
                let complete_dispatched_calls: HashSet<CallId> = items
                    .iter()
                    .filter_map(|item| match item {
                        ModelContextItem::ToolResult { call, .. }
                            if active.dispatched_calls.contains(call) =>
                        {
                            Some(call.clone())
                        }
                        _ => None,
                    })
                    .collect();
                items.retain(|item| match item {
                    item if item.starts_exchange() => true,
                    ModelContextItem::AssistantCall { call, .. } => {
                        complete_dispatched_calls.contains(call.call())
                    }
                    ModelContextItem::ToolResult { call, .. } => {
                        complete_dispatched_calls.contains(call)
                    }
                    _ => is_context_notice(item) || is_retained_evidence(item),
                });
                if history_exchange_effects_certain(&items) {
                    // The terminal summary says the effect was uncertain but
                    // no corresponding result can be carried forward.
                    state.history_safety_exhausted = true;
                }
            }
            for item in &mut items {
                if matches!(item, ModelContextItem::UserImage { .. })
                    && item.payload_bytes() > item.context_budget_bytes()
                {
                    *item = retained_input(item);
                }
            }
            // The final answer is already persisted. Keep the next run's
            // retained cache within the local byte budget without publishing
            // another nonterminal event during finalization; source records
            // and outcome uncertainty stay unchanged.
            let memory = memory_bytes(active.derived_memory.as_deref());
            let max_context_bytes = active.context_management.max_conversation_bytes();
            if outcome == RunOutcome::Completed
                && source_is_archived(&self.shared, &active)
                && conversation_bytes(&items).saturating_add(memory) > max_context_bytes
                && let Ok(previews) = project_archived_outputs(&items, false)
                && conversation_bytes(&previews).saturating_add(memory) <= max_context_bytes
            {
                items = previews;
            }
            // The completed request can contain inherited exchanges plus the
            // new answer. Admit the current exchange as before, then let the
            // cache's whole-exchange eviction enforce its aggregate ceiling.
            // Checking the entire projected transcript here would silently
            // keep stale history whenever appending an answer crosses the cap.
            let current_items = if outcome == RunOutcome::Completed {
                &items[active.history_len..]
            } else {
                &items
            };
            if !context_calls_are_paired(&items) {
                // Never cache orphan results or incomplete calls, including
                // defensive terminal paths that bypass normal recording.
                state.history_safety_exhausted = true;
            } else if current_items.len() <= self.shared.context_items_bound
                && conversation_bytes(current_items) <= max_context_bytes
            {
                if outcome == RunOutcome::Completed && active.pending_omission_items > 0 {
                    state
                        .history_omissions
                        .retain(|omission| omission.session != active.session);
                }
                if outcome == RunOutcome::Completed && active.inherited_history {
                    // Commit the selected projection, not the original cache:
                    // omitted summary sources must not reappear next submit.
                    state
                        .history
                        .retain(|exchange| exchange.session != active.session);
                }
                let mut exchanges: Vec<Vec<ModelContextItem>> = Vec::new();
                for item in items {
                    if exchanges.is_empty() || item.starts_exchange() {
                        exchanges.push(Vec::new());
                    }
                    exchanges.last_mut().expect("exchange exists").push(item);
                }
                let last = exchanges.len().saturating_sub(1);
                for (index, items) in exchanges.into_iter().enumerate() {
                    state.history.push_back(RetainedExchange {
                        session: active.session.clone(),
                        items,
                        derived_memory: if outcome == RunOutcome::Completed && index == last {
                            active.derived_memory.clone()
                        } else {
                            None
                        },
                    });
                }
                while state
                    .history
                    .iter()
                    .map(|exchange| {
                        exchange.items.len() + usize::from(exchange.derived_memory.is_some())
                    })
                    .sum::<usize>()
                    > self.shared.context_items_bound
                    || state
                        .history
                        .iter()
                        .map(|exchange| {
                            conversation_bytes(&exchange.items)
                                .saturating_add(memory_bytes(exchange.derived_memory.as_deref()))
                        })
                        .sum::<usize>()
                        > max_context_bytes
                {
                    if let Some(index) = state
                        .history
                        .iter()
                        .position(|exchange| history_exchange_effects_certain(&exchange.items))
                    {
                        let removed = &state.history[index];
                        let session = removed.session.clone();
                        let removed_items = removed.items.len();
                        state.history.remove(index);
                        mark_history_omitted(&mut state, session, removed_items);
                    } else {
                        // Do not rewrite the completed outcome. Bound the
                        // cache, but latch a fail-closed state before losing
                        // evidence: no later run in this runtime may call the
                        // model or dispatch tools based on incomplete history.
                        state.history_safety_exhausted = true;
                        if let Some(discarded) = state.history.pop_back() {
                            mark_history_omitted(
                                &mut state,
                                discarded.session,
                                discarded.items.len(),
                            );
                        }
                    }
                }
            } else {
                let omitted_items = if outcome == RunOutcome::Completed && active.inherited_history
                {
                    // Cache rejection must not resurrect source exchanges
                    // removed from this completed run's selected projection.
                    // Keep uncertain effects even when their replacement
                    // cannot be admitted into the finite cache.
                    let mut removed_items = current_items.len();
                    state.history.retain(|exchange| {
                        let remove = exchange.session == active.session
                            && history_exchange_effects_certain(&exchange.items);
                        if remove {
                            removed_items = removed_items.saturating_add(exchange.items.len());
                        }
                        !remove
                    });
                    removed_items
                } else {
                    items.len()
                };
                mark_history_omitted(&mut state, active.session.clone(), omitted_items);
                if preserve_uncertain_exchange || !history_exchange_effects_certain(&items) {
                    state.history_safety_exhausted = true;
                }
            }
        }
        if outcome == RunOutcome::Completed {
            active.explorations.parent_completed();
        }
        state.last = Some(FinishedRun {
            run: active.run.clone(),
            session: active.session.clone(),
            outcome,
            last_seq: active.last_seq,
            outcomes: active.outcomes.clone(),
            truncated: active.data_dropped || delivery_truncated,
            terminal_delivered,
            explorations: active.explorations,
        });
        self.shared.terminal_changed.notify_waiters();
    }
    pub(super) async fn on_driver_failure(&self, run: &RunId, join: tokio::task::JoinError) {
        let message = if join.is_panic() {
            "run driver panicked"
        } else {
            "run driver ended without a terminal outcome"
        };
        self.finish_run(
            run,
            RunOutcome::Failed,
            Some(runtime_error(ErrorCategory::Internal, message)),
        )
        .await;
    }
}

pub(super) fn denied_context(
    active: &mut ActiveRun,
    candidate: &CallCandidate,
    call: &CallId,
    outcome: &ToolOutcome,
    reasoning: Option<String>,
) -> Result<ModelContextItem, Terminal> {
    let tool = ToolId::new(candidate.tool_name(), nxa_core::M0_REVISION)
        .map_err(|_| Terminal::failed_internal("denied tool identity is invalid"))?;
    active.conversation.push(
        ModelContextItem::assistant_denied_call(call.clone(), candidate.clone(), reasoning)
            .map_err(Terminal::failed)?,
    );
    ModelContextItem::tool_result(
        call.clone(),
        candidate.item_key(),
        candidate.provider_ref(),
        tool,
        outcome.clone(),
    )
    .map_err(Terminal::failed)
}
pub(super) fn record_denied(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    call: CallId,
    outcome: ToolOutcome,
) {
    active.outcomes.push(OutcomeSummary {
        call: call.clone(),
        status: outcome.status(),
        effect: outcome.effect(),
        evidence: outcome.evidence(),
    });
    let delivery = emit_control(
        shared,
        active,
        run,
        EventPayload::ToolFinished(ToolFinishedInfo { call, outcome }),
    );
    apply_required_control_outcome(active, delivery);
}
pub(super) fn withheld_outcome(outcome: &ToolOutcome) -> ToolOutcome {
    ToolOutcome::new(
        outcome.status(),
        outcome.effect(),
        outcome.evidence(),
        "tool result withheld after revocation",
        true,
    )
    .expect("bounded redaction")
}
pub(super) fn bound_outcome(shared: &Arc<Shared>, outcome: ToolOutcome) -> ToolOutcome {
    let budget = shared.effective_output_budget;
    if outcome.content().len() <= budget {
        return outcome;
    }
    let mut content = outcome.content().to_owned();
    let mut end = budget;
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    content.truncate(end);
    ToolOutcome::from_bounded_content(
        outcome.status(),
        outcome.effect(),
        outcome.evidence(),
        content,
        true,
    )
    .expect("bounded outcome preserves the original valid fields")
}
/// Per-counter final usage merge: a terminal `Some` wins, a terminal `None`
/// retains the last final `Some`, and a counter with no known final value
/// stays unknown instead of being downgraded to zero.
pub(super) fn merge_final_usage(last: Option<Usage>, terminal: Usage) -> Usage {
    let last_final = last.filter(|usage| usage.finality() == nxa_core::UsageFinality::Final);
    let input = terminal
        .input_tokens()
        .or_else(|| last_final.and_then(|usage| usage.input_tokens()));
    let output = terminal
        .output_tokens()
        .or_else(|| last_final.and_then(|usage| usage.output_tokens()));
    let cache_read = terminal
        .cache_read_input_tokens()
        .or_else(|| last_final.and_then(|usage| usage.cache_read_input_tokens()));
    let cache_write = terminal
        .cache_write_input_tokens()
        .or_else(|| last_final.and_then(|usage| usage.cache_write_input_tokens()));
    Usage::new(input, output, nxa_core::UsageFinality::Final).with_cache(cache_read, cache_write)
}
pub(super) fn deny_queued(active: &mut ActiveRun, queued: QueuedCall, reason: &str) -> RunState {
    active.outcome_slot = Some((queued.call.call().clone(), denied_outcome(reason)));
    active.current = Some(CurrentCall {
        call: queued.call,
        item_key: queued.item_key,
        provider_ref: queued.provider_ref,
        binding: None,
        dispatched: false,
    });
    RunState::RecordingResult
}
pub(super) fn denied_outcome(message: &str) -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::Denied,
        EffectState::NotStarted,
        Evidence::HostObserved,
        message,
        false,
    )
    .expect("static safe denial builds")
}
pub(super) fn cancelled_outcome(message: &'static str) -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::Cancelled,
        EffectState::Unknown,
        Evidence::Uncertain,
        message,
        false,
    )
    .expect("static safe cancellation builds")
}
pub(super) fn timeout_outcome(message: &'static str) -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::TimedOut,
        EffectState::Unknown,
        Evidence::Uncertain,
        message,
        false,
    )
    .expect("static safe timeout builds")
}
pub(super) fn failed_outcome(message: &'static str) -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::Failed,
        EffectState::Unknown,
        Evidence::Uncertain,
        message,
        false,
    )
    .expect("static safe failure builds")
}
pub(super) fn unavailable_outcome(message: &'static str) -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::Failed,
        EffectState::NotStarted,
        Evidence::HostObserved,
        message,
        false,
    )
    .expect("static safe backend-unavailable outcome builds")
}
pub(super) fn run_event(active: &ActiveRun, seq: EventSequence, payload: EventPayload) -> RunEvent {
    RunEvent::new(active.session.clone(), active.run.clone(), seq, payload)
}
pub(super) fn snapshot_of_active(active: &ActiveRun) -> Option<Snapshot> {
    let now = active.started.elapsed();
    let pending: Vec<ApprovalId> = active
        .pending
        .iter()
        .filter(|(_, pending)| !pending.binding.is_expired(now))
        .map(|(approval, _)| approval.clone())
        .collect();
    snapshot_view(
        &active.session,
        &active.run,
        active.last_seq,
        RunLifecycle::Active,
        pending,
        active.outcomes.clone(),
        active.data_dropped || active.delivery_closed,
    )
}
pub(super) fn snapshot_of_finished(last: &FinishedRun) -> Option<Snapshot> {
    snapshot_view(
        &last.session,
        &last.run,
        last.last_seq,
        RunLifecycle::Finalized(last.outcome),
        Vec::new(),
        last.outcomes.clone(),
        last.truncated,
    )
}
pub(super) fn snapshot_view(
    session: &SessionId,
    run: &RunId,
    last_seq: Option<EventSequence>,
    lifecycle: RunLifecycle,
    pending: Vec<ApprovalId>,
    mut known: Vec<OutcomeSummary>,
    truncated: bool,
) -> Option<Snapshot> {
    let truncated = if known.len() > Limits::MAX_SNAPSHOT_KNOWN_OUTCOMES {
        let excess = known.len() - Limits::MAX_SNAPSHOT_KNOWN_OUTCOMES;
        known.drain(..excess);
        true
    } else {
        truncated
    };
    Snapshot::new(
        session.clone(),
        run.clone(),
        last_seq,
        lifecycle,
        pending,
        known,
        truncated,
    )
    .ok()
}
