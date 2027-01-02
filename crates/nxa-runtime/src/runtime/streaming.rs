use super::*;

impl Runtime {
    /// Publishes one provisional provider event while its turn is still in
    /// flight. Text, call previews and usage estimates publish immediately;
    /// sensitive reasoning publishes only with explicit presentation opt-in.
    /// Candidates and terminals are
    /// withheld by contract and arrive through the validated batch, so
    /// nothing streamed can dispatch work or conclude a turn early. Events
    /// for a stale, cancelled, or finished run publish nothing.
    pub(super) async fn publish_provisional(
        &self,
        run: &RunId,
        turn: &TurnId,
        event: ProviderEvent,
        prefix: &mut StreamedPrefix,
    ) {
        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return;
        };
        if &active.run != run
            || active.cancelled
            || active.token.is_cancelled()
            || !self.authorized()
        {
            return;
        }
        prefix.event_count = prefix.event_count.saturating_add(1);
        if let ProviderEvent::TextDelta { item_key, .. }
        | ProviderEvent::ToolCallDelta { item_key, .. } = &event
            && let Err(error) = ItemKey::new(item_key.as_str())
        {
            active.data_dropped = true;
            active.force_terminal = Some(RunOutcome::Failed);
            active.terminal = Some(RunOutcome::Failed);
            active.terminal_error = Some(error);
            active.token.cancel();
            active.wake.notify_one();
            return;
        }
        match event {
            ProviderEvent::ReasoningDelta { text } => {
                if !record_provisional(prefix, text.len(), self.shared.effective_output_budget) {
                    active.data_dropped = true;
                    mark_provisional_exceeded(
                        &self.shared,
                        run,
                        prefix,
                        "provisional text and reasoning exceed the output byte budget",
                    );
                    active.token.cancel();
                    return;
                }
                prefix.reasoning.push_str(&text);
                if active.pending_compaction.is_none() {
                    emit_reasoning(&self.shared, active, run, turn, &text);
                }
            }
            ProviderEvent::TextDelta { item_key, text } => {
                if !record_provisional(prefix, text.len(), self.shared.effective_output_budget) {
                    active.data_dropped = true;
                    mark_provisional_exceeded(
                        &self.shared,
                        run,
                        prefix,
                        "provisional text and reasoning exceed the output byte budget",
                    );
                    active.token.cancel();
                    return;
                }
                if !prefix.text.contains_key(&item_key) && !record_identity(prefix, item_key.len())
                {
                    active.data_dropped = true;
                    mark_provisional_exceeded(
                        &self.shared,
                        run,
                        prefix,
                        "provisional identity byte budget exhausted",
                    );
                    active.token.cancel();
                    return;
                }
                let accumulated = prefix.text.entry(item_key.clone()).or_default();
                let held = possible_projection_echo(accumulated);
                accumulated.push_str(&text);
                if active.pending_compaction.is_none() {
                    // Reuse the bounded validation buffer. Never publish a
                    // possible prefill echo before checking the final batch.
                    if possible_projection_echo(accumulated) {
                        return;
                    }
                    let visible = if held { accumulated.as_str() } else { &text };
                    buffer_text_fragments(&self.shared, active, run, turn, &item_key, visible);
                    flush_text(&self.shared, active);
                }
            }
            ProviderEvent::ToolCallDelta { item_key, .. } => {
                if !prefix.preview_keys.contains(&item_key)
                    && !record_identity(prefix, item_key.len())
                {
                    active.data_dropped = true;
                    mark_provisional_exceeded(
                        &self.shared,
                        run,
                        prefix,
                        "provisional identity byte budget exhausted",
                    );
                    active.token.cancel();
                    return;
                }
                prefix.preview_keys.insert(item_key.clone());
                if active.pending_compaction.is_none() {
                    emit_data(
                        &self.shared,
                        active,
                        run,
                        EventPayload::ToolCallPreview { item_key },
                    );
                }
            }
            ProviderEvent::Retrying {
                attempt,
                max_attempts,
                delay_seconds,
                category,
            } => {
                prefix.retry_reported = true;
                self.shared.diagnostic(format_args!(
                    "nxa-runtime: provider retry run={} turn={} attempt={attempt}/{max_attempts} delay_seconds={delay_seconds} error_category={category:?}",
                    run.as_str(),
                    turn.as_str(),
                ));
                if active.pending_compaction.is_none() {
                    let outcome = emit_control(
                        &self.shared,
                        active,
                        run,
                        EventPayload::ModelRequestRetrying {
                            turn: turn.clone(),
                            attempt,
                            max_attempts,
                            delay_seconds,
                            category,
                        },
                    );
                    apply_control_outcome(active, outcome);
                }
            }
            ProviderEvent::Usage(usage) => {
                if usage.finality() == UsageFinality::Provisional
                    && prefix.usage_prefix.len() < crate::protocol::MAX_BATCH_EVENTS
                {
                    prefix.usage_prefix.push(usage);
                }
                publish_usage(
                    &self.shared,
                    active,
                    run,
                    usage,
                    &mut prefix.usage_updates,
                    true,
                );
            }
            ProviderEvent::ToolCallReady(_)
            | ProviderEvent::TurnFinished(_)
            | ProviderEvent::Failed(_) => {}
        }
    }
    /// Drains buffered provisional events after the provider turn joined,
    /// publishing each exactly once ahead of batch ingestion. The join can
    /// win the channel race while streamed prefixes are still queued; without
    /// this drain they would be silently dropped and the batch would publish
    /// them a second time.
    pub(super) async fn drain_stream(
        &self,
        run: &RunId,
        turn: &TurnId,
        stream_rx: &mut mpsc::Receiver<(ProviderEvent, OwnedSemaphorePermit)>,
        prefix: &mut StreamedPrefix,
    ) {
        while let Ok((event, permit)) = stream_rx.try_recv() {
            drop(permit);
            self.publish_provisional(run, turn, event, prefix).await;
        }
    }
    pub(super) async fn ingest_model_batch(
        &self,
        run: &RunId,
        turn: &TurnId,
        events: Vec<ProviderEvent>,
        prefix: &mut StreamedPrefix,
    ) -> Result<RunState, Terminal> {
        {
            let mut state = self.shared.state.lock().await;
            if let Some(active) = state.active.as_ref().filter(|active| &active.run == run)
                && let Some(outcome) = active.terminal
            {
                return Err(Terminal {
                    outcome,
                    error: active.terminal_error.clone(),
                });
            }
            if let Some(active) = state.active.as_mut().filter(|active| &active.run == run)
                && active.pending_compaction.is_some()
            {
                if matches!(events.last(), Some(ProviderEvent::TurnFinished(finished)) if finished.reason() == FinishReason::OutputLimit)
                {
                    self.shared.diagnostic(format_args!(
                        "nxa-runtime: summary output limit run={} turn={} event_count={}",
                        run.as_str(),
                        turn.as_str(),
                        events.len(),
                    ));
                }
                return context_compaction::ingest_summary(
                    &self.shared,
                    active,
                    run,
                    events,
                    prefix,
                );
            }
        }
        // Full-turn atomic validation: duplicate references, partial/final
        // disagreement, and finish-reason conflicts fail before any
        // admission, identity consumption, or queue mutation. A malformed
        // failure remains terminal even if its primary provider cause is an
        // otherwise recoverable access category.
        let mut effective_limits = self.shared.limits;
        effective_limits.max_tool_output_bytes = self.shared.effective_output_budget;
        // A complete oversized edit can be discarded and replanned, never
        // admitted. Still validate the whole batch at the representation cap
        // so malformed turns cannot opt into recovery.
        let argument_budget = effective_limits.max_arg_assembly_bytes;
        let oversized_calls = events.iter().filter_map(|event| match event {
            ProviderEvent::ToolCallReady(call) if call.arguments_json().len() > argument_budget => {
                Some(call)
            }
            _ => None,
        });
        let oversized_edit = events.len() <= crate::protocol::MAX_BATCH_EVENTS
            && matches!(events.last(), Some(ProviderEvent::TurnFinished(finished))
                if finished.reason() == FinishReason::ToolCalls)
            && oversized_calls.clone().next().is_some()
            && oversized_calls
                .clone()
                .all(|call| matches!(call.tool_name(), "host_write" | "host_patch"));
        if oversized_edit {
            effective_limits.max_arg_assembly_bytes = Limits::MAX_ARG_ASSEMBLY_BYTES;
        }
        if let Err(protocol_error) = crate::protocol::validate_batch(&events, &effective_limits) {
            if let Some(ProviderEvent::Failed(error)) = events.last()
                && !events[..events.len() - 1]
                    .iter()
                    .any(ProviderEvent::is_terminal)
            {
                let error = error.clone();
                return Err(if error.category() == ErrorCategory::Cancelled {
                    Terminal::cancelled_with(error)
                } else {
                    Terminal::failed(error)
                });
            }
            return Err(Terminal::failed(protocol_error));
        }
        if oversized_edit {
            for call in oversized_calls {
                nxa_validation::parse_object(call.arguments_json(), Limits::MAX_ARG_ASSEMBLY_BYTES)
                    .map_err(Terminal::failed)?;
            }
        }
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
            return Err(Terminal::limit(
                "run duration exhausted before accepting provider response",
            ));
        }
        let mut candidates = Vec::new();
        let mut text_items: Vec<(String, String)> = Vec::new();
        for event in &events {
            if let ProviderEvent::TextDelta { item_key, text } = event {
                if let Some(entry) = text_items.iter_mut().find(|(key, _)| key == item_key) {
                    entry.1.push_str(text);
                } else {
                    text_items.push((item_key.clone(), text.clone()));
                }
            }
        }
        let terminal = match events.last() {
            Some(ProviderEvent::TurnFinished(finished)) => Some(Ok(finished.clone())),
            Some(ProviderEvent::Failed(error)) => Some(Err(error.clone())),
            _ => None,
        };
        let successful_turn = terminal.as_ref().is_some_and(Result::is_ok);
        context_compaction::calibrate_estimate(active, &events);
        let mut streamed_index = 0;
        let mut usage_prefix_matches = true;
        let mut unmatched_usage = prefix.usage_prefix.clone();
        for usage in events.iter().filter_map(|event| match event {
            ProviderEvent::Usage(usage) if usage.finality() == UsageFinality::Provisional => {
                Some(*usage)
            }
            _ => None,
        }) {
            if successful_turn {
                if streamed_index < prefix.usage_prefix.len()
                    && prefix.usage_prefix[streamed_index] != usage
                {
                    usage_prefix_matches = false;
                    break;
                }
                if streamed_index < prefix.usage_prefix.len() {
                    prefix.usage_replayed.push(usage);
                    streamed_index += 1;
                }
            } else if let Some(index) = unmatched_usage.iter().position(|item| *item == usage) {
                unmatched_usage.remove(index);
                prefix.usage_replayed.push(usage);
            }
        }
        if successful_turn && !usage_prefix_matches {
            return Err(Terminal::failed(runtime_error(
                ErrorCategory::Protocol,
                "authoritative provider usage does not match its streamed prefix",
            )));
        }
        if successful_turn {
            let authoritative_reasoning: String = events
                .iter()
                .filter_map(|event| match event {
                    ProviderEvent::ReasoningDelta { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            if !authoritative_reasoning.starts_with(&prefix.reasoning) {
                return Err(Terminal::failed(runtime_error(
                    ErrorCategory::Protocol,
                    "authoritative provider reasoning does not match its streamed prefix",
                )));
            }
            for (item_key, streamed) in &prefix.text {
                if !text_items.iter().any(|(key, _)| key == item_key) && !streamed.is_empty() {
                    return Err(Terminal::failed(runtime_error(
                        ErrorCategory::Protocol,
                        "authoritative provider batch omitted streamed text",
                    )));
                }
            }
            for (item_key, authoritative) in &text_items {
                if !authoritative.starts_with(prefix.text.get(item_key).map_or("", String::as_str))
                {
                    return Err(Terminal::failed(runtime_error(
                        ErrorCategory::Protocol,
                        "authoritative provider text does not match its streamed prefix",
                    )));
                }
            }
        }
        if successful_turn
            && text_items
                .iter()
                .any(|(_, text)| projection_echo(active, text))
        {
            return Err(Terminal::failed(runtime_error(
                ErrorCategory::Protocol,
                "provider echoed internal context instead of answering the request",
            )));
        }
        let mut remaining_prefix: HashMap<String, usize> = prefix
            .text
            .iter()
            .filter(|(_, text)| !possible_projection_echo(text))
            .map(|(key, text)| (key.clone(), text.len()))
            .collect();
        // Keep the authoritative trace for replay, while publishing only the
        // suffix not already delivered provisionally.
        let mut reasoning = String::new();
        let mut reasoning_skip = if successful_turn || prefix.reasoning.is_empty() {
            prefix.reasoning.len()
        } else {
            usize::MAX
        };
        for event in &events {
            if active.terminal.is_some() {
                break;
            }
            match event {
                ProviderEvent::ReasoningDelta { text } => {
                    reasoning.push_str(text);
                    let mut skip = reasoning_skip.min(text.len());
                    while !text.is_char_boundary(skip) {
                        skip -= 1;
                    }
                    reasoning_skip = reasoning_skip.saturating_sub(skip);
                    if skip < text.len() {
                        emit_reasoning(&self.shared, active, run, turn, &text[skip..]);
                    }
                }
                ProviderEvent::TextDelta { item_key, text } => {
                    let skip = if successful_turn {
                        let remaining = remaining_prefix.entry(item_key.clone()).or_default();
                        let mut skip = (*remaining).min(text.len());
                        while !text.is_char_boundary(skip) {
                            skip -= 1;
                        }
                        *remaining -= skip;
                        skip
                    } else if prefix.text.contains_key(item_key) {
                        text.len()
                    } else {
                        0
                    };
                    if skip < text.len() {
                        buffer_text_fragments(
                            &self.shared,
                            active,
                            run,
                            turn,
                            item_key,
                            &text[skip..],
                        );
                    }
                }
                ProviderEvent::ToolCallDelta { item_key, .. } => {
                    if !prefix.preview_keys.contains(item_key) {
                        emit_data(
                            &self.shared,
                            active,
                            run,
                            EventPayload::ToolCallPreview {
                                item_key: item_key.clone(),
                            },
                        );
                    }
                }
                ProviderEvent::ToolCallReady(candidate) => {
                    if !oversized_edit {
                        candidates.push(candidate.clone());
                    }
                }
                ProviderEvent::Usage(usage) => {
                    if usage.finality() == UsageFinality::Provisional
                        && let Some(index) =
                            prefix.usage_replayed.iter().position(|item| item == usage)
                    {
                        prefix.usage_replayed.remove(index);
                        continue;
                    }
                    publish_usage(
                        &self.shared,
                        active,
                        run,
                        *usage,
                        &mut prefix.usage_updates,
                        usage.finality() == UsageFinality::Provisional,
                    );
                }
                ProviderEvent::TurnFinished(finished) => {
                    // Per-counter final merge: terminal `Some` wins, terminal
                    // `None` retains the last final `Some`, and a missing
                    // counter stays unknown instead of being downgraded.
                    let merged = merge_final_usage(active.last_usage, finished.usage());
                    publish_usage(
                        &self.shared,
                        active,
                        run,
                        merged,
                        &mut prefix.usage_updates,
                        false,
                    );
                }
                ProviderEvent::Retrying { .. } => {}
                ProviderEvent::Failed(_) => {}
            }
        }
        if active.terminal.is_some() {
            return Ok(RunState::Finished);
        }
        if StdInstant::now() >= active.deadline {
            return Err(Terminal::limit(
                "run duration exhausted before accepting provider response",
            ));
        }
        flush_text(&self.shared, active);
        let Some(terminal) = terminal else {
            return Err(Terminal::failed(runtime_error(
                ErrorCategory::Protocol,
                "provider batch ended without a terminal event",
            )));
        };
        let discarded = match &terminal {
            Err(_) => true,
            Ok(finished) => matches!(
                finished.reason(),
                FinishReason::Incomplete | FinishReason::OutputLimit
            ),
        };
        let continuation = terminal
            .as_ref()
            .ok()
            .and_then(|finished| finished.continuation());
        let continuation_compatible = continuation.is_none_or(|continuation| {
            let adapter = self.provider().adapter_identity();
            let scope = self.provider().continuation_scope(&active.profile);
            continuation.is_compatible_with(adapter, &scope)
        });
        let mut output_limit = None;
        let mut recovery_attempted = false;
        if oversized_edit
            || matches!(&terminal, Ok(finished) if finished.reason() == FinishReason::OutputLimit)
        {
            let mut progress = HashMap::<&str, usize>::new();
            let mut candidate_count = 0;
            for event in &events {
                match event {
                    ProviderEvent::ToolCallDelta {
                        item_key,
                        assembled_bytes,
                    } => {
                        let bytes = progress.entry(item_key).or_default();
                        *bytes = (*bytes).max(*assembled_bytes);
                    }
                    ProviderEvent::ToolCallReady(_) => candidate_count += 1,
                    _ => {}
                }
            }
            let argument_progress_bytes = progress
                .values()
                .copied()
                .fold(0usize, usize::saturating_add);
            let text_bytes = text_items.iter().map(|(_, text)| text.len()).sum::<usize>();
            let kind = if oversized_edit {
                OutputLimitNotice::OversizedEdit
            } else if candidate_count > 0 || !progress.is_empty() || !prefix.preview_keys.is_empty()
            {
                OutputLimitNotice::Tool
            } else if text_items.iter().any(|(_, text)| !text.trim().is_empty()) {
                OutputLimitNotice::Text
            } else if !reasoning.trim().is_empty() {
                OutputLimitNotice::Reasoning
            } else {
                OutputLimitNotice::Empty
            };
            output_limit = Some(kind);
            recovery_attempted = !active.command_follow_up
                && active.pending_output_retry.is_none()
                && active.continuation.is_none()
                && continuation.is_none()
                && continuation_compatible
                && !active.cancelled
                && !active.token.is_cancelled()
                && StdInstant::now() < active.deadline
                && self
                    .shared
                    .limits
                    .check_model_turns(active.turns_used + 1)
                    .is_ok()
                && (kind != OutputLimitNotice::Reasoning
                    || self.provider().can_reduce_reasoning(run));
            let adjustment = match (recovery_attempted, kind) {
                (false, _) => "stop",
                (true, OutputLimitNotice::Reasoning) => "lower_reasoning",
                (true, OutputLimitNotice::OversizedEdit) => "split_edit",
                (true, OutputLimitNotice::Tool) => "smaller_call",
                (true, _) => "concise",
            };
            self.shared.diagnostic(format_args!(
                "model output limit: run={} turn={} text_bytes={text_bytes} reasoning_bytes={} candidate_count={candidate_count} argument_progress_bytes={argument_progress_bytes} recovery_attempted={recovery_attempted} oversized_edit={oversized_edit} class={} cap={:?} adjustment={adjustment} previous={:?}",
                run.as_str(), turn.as_str(), reasoning.len(), kind.as_str(), prefix.request_cap, active.pending_output_retry,
            ));
        }
        if let Some(previous) = active.pending_output_retry {
            self.shared.diagnostic(format_args!(
                "model output retry: run={} turn={} previous={} cap={:?} finish={:?}",
                run.as_str(),
                turn.as_str(),
                previous.as_str(),
                prefix.request_cap,
                terminal
                    .as_ref()
                    .map(|t| t.reason())
                    .map_err(|e| e.category())
            ));
        }
        if discarded || oversized_edit {
            // Both the drained streamed prefix and any authoritative batch
            // suffix must precede this marker, even for non-streaming providers.
            let outcome = emit_control(
                &self.shared,
                active,
                run,
                EventPayload::ModelResponseDiscarded {
                    turn: turn.clone(),
                    output_limit,
                    retry: recovery_attempted,
                },
            );
            apply_control_outcome(active, outcome);
            if active.terminal.is_some() {
                return Ok(RunState::Finished);
            }
        }
        // Retry notices also count as streamed events. Without any accepted
        // prefix content they mean the adapter already exhausted its own
        // bounded schedule, so a fresh runtime turn would only repeat it.
        let partial_output = !prefix.text.is_empty()
            || !prefix.reasoning.is_empty()
            || !prefix.preview_keys.is_empty()
            || !prefix.usage_prefix.is_empty()
            || !text_items.is_empty()
            || !reasoning.is_empty();
        match terminal {
            Err(error) => {
                if error.category() == ErrorCategory::Cancelled {
                    Err(Terminal::cancelled_with(error))
                } else if provider_access_failure(&error)
                    && !active.command_follow_up
                    && active.continuation.is_none()
                    && partial_output
                    && active.access_failure_attempts < MAX_PROVIDER_RECOVERY_ATTEMPTS
                {
                    // Output may already be visible, so this is a fresh model
                    // turn, not a replay. No failed candidate or partial text
                    // enters accepted context; the host notice is bounded.
                    active.response_recovery_note = Some(
                        "The previous model invocation failed before a complete response was accepted. Its partial response and proposed tool calls were discarded; no proposed action executed. Choose the next small step from the accepted conversation, without reconstructing incomplete tool calls.",
                    );
                    drop(state);
                    self.wait_provider_recovery(run, turn, &error).await?;
                    Ok(RunState::CallingModel)
                } else {
                    Err(Terminal::failed(error))
                }
            }
            Ok(finished) => {
                active.turns_used += 1;
                if let Some(kind) = output_limit {
                    if !continuation_compatible {
                        return Err(Terminal::failed(runtime_error(
                            ErrorCategory::UnsupportedCapability,
                            "provider continuation is incompatible with this profile",
                        )));
                    }
                    if active.cancelled || active.token.is_cancelled() {
                        return Err(Terminal::cancelled());
                    }
                    if StdInstant::now() >= active.deadline {
                        return Err(Terminal::limit("run duration exhausted"));
                    }
                    if recovery_attempted {
                        // Drop the entire response: no candidate identity is allocated,
                        // and no text, reasoning, arguments, or opaque state is replayed.
                        // Request projection owns the bounded host recovery instruction.
                        if oversized_edit {
                            active.response_recovery_note = Some(
                                "The previous edit exceeded the per-call JSON argument limit. The whole response was discarded; no proposed tool ran. Split the work into smaller files or create a small skeleton and use focused host_patch edits. Do not repeat the full write.",
                            );
                        } else {
                            active.output_limit_recovery_used = true;
                        }
                        active.pending_output_retry = Some(kind);
                        return Ok(RunState::CallingModel);
                    }
                    if oversized_edit {
                        return Err(Terminal::limit(
                            "tool arguments exceed the configured byte limit; split the edit into smaller patches",
                        ));
                    }
                    if kind == OutputLimitNotice::Reasoning {
                        return Err(Terminal::limit(if active.pending_output_retry.is_some() {
                            "model output limit reached during reasoning on retry; simplify the task or switch models"
                        } else {
                            "model output limit reached during reasoning; no safe retry available, simplify the task or switch models"
                        }));
                    }
                    return Err(Terminal::limit("model output limit reached"));
                }
                if !continuation_compatible {
                    return Err(Terminal::failed(runtime_error(
                        ErrorCategory::UnsupportedCapability,
                        "provider continuation is incompatible with this profile",
                    )));
                }
                if finished.reason() == FinishReason::Incomplete {
                    if active.continuation.is_some() || finished.continuation().is_some() {
                        return Err(Terminal::failed(runtime_error(
                            ErrorCategory::Protocol,
                            "incomplete response cannot safely resume opaque continuation",
                        )));
                    }
                    self.shared
                        .limits
                        .check_model_turns(active.turns_used)
                        .map_err(|_| Terminal::limit("model turn budget exhausted"))?;
                    active.response_recovery_note = Some(
                        "The previous model response ended incomplete and was discarded, including proposed tool calls. No proposed action executed. Choose the next small step from the accepted conversation; do not reconstruct or continue incomplete tool calls.",
                    );
                    return Ok(RunState::CallingModel);
                }
                active.access_failure_attempts = 0;
                active.response_recovery_note = None;
                if let Some(continuation) = finished.continuation().cloned() {
                    active.continuation = Some(continuation);
                }
                match finished.reason() {
                    FinishReason::Stop => {
                        active.pending_output_retry = None;
                        if text_items.iter().all(|(_, text)| text.is_empty())
                            && !reasoning.is_empty()
                        {
                            active.conversation.push(
                                ModelContextItem::assistant_reasoning(reasoning.clone())
                                    .map_err(Terminal::failed)?,
                            );
                        }
                        append_assistant_text(active, text_items, &reasoning)?;
                        Err(Terminal::completed())
                    }
                    FinishReason::Refusal => Err(Terminal::refused()),
                    FinishReason::OutputLimit => {
                        unreachable!("output limit handled before continuation adoption")
                    }
                    FinishReason::Incomplete => {
                        unreachable!("incomplete response handled before continuation adoption")
                    }
                    FinishReason::ToolCalls => {
                        if candidates.is_empty() {
                            return Err(Terminal::failed(runtime_error(
                                ErrorCategory::Protocol,
                                "tool-call turn carried no complete candidates",
                            )));
                        }
                        let has_text = text_items.iter().any(|(_, text)| !text.is_empty());
                        append_assistant_text(active, text_items, &reasoning)?;
                        self.admit_candidates(
                            active,
                            turn,
                            candidates,
                            if has_text { "" } else { &reasoning },
                        )?;
                        active.pending_output_retry = None;
                        Ok(RunState::ValidatingTools)
                    }
                }
            }
        }
    }
}

pub(super) fn possible_projection_echo(text: &str) -> bool {
    [nxa_context::EVIDENCE_LABEL, nxa_context::MEMORY_LABEL]
        .iter()
        .any(|label| label.starts_with(text) || text.starts_with(label))
}
pub(super) fn current_call_id(active: &ActiveRun) -> Option<CallId> {
    active
        .current
        .as_ref()
        .map(|current| current.call.call().clone())
}
pub(super) fn abandon_pending(active: &mut ActiveRun) {
    active.pending.clear();
}
pub(super) fn mark_provisional_exceeded(
    shared: &Shared,
    run: &RunId,
    prefix: &mut StreamedPrefix,
    reason: &'static str,
) {
    prefix.exceeded = Some(reason);
    shared.diagnostic(format_args!(
        "nxa-runtime: provisional limit run={} reason={} events={} text_bytes={} identity_bytes={} usage_updates={} output_byte_limit={}",
        run.as_str(), reason, prefix.event_count, prefix.retained_bytes,
        prefix.identity_bytes, prefix.usage_prefix.len(), shared.effective_output_budget,
    ));
}
pub(super) fn record_provisional(
    prefix: &mut StreamedPrefix,
    bytes: usize,
    byte_limit: usize,
) -> bool {
    if prefix.retained_bytes.saturating_add(bytes) > byte_limit {
        return false;
    }
    prefix.retained_bytes += bytes;
    true
}
pub(super) fn record_identity(prefix: &mut StreamedPrefix, bytes: usize) -> bool {
    if prefix.identity_bytes.saturating_add(bytes) > PROVISIONAL_STREAM_BYTE_CAPACITY {
        return false;
    }
    prefix.identity_bytes += bytes;
    true
}
pub(super) fn provisional_event_bytes(event: &ProviderEvent) -> usize {
    match event {
        ProviderEvent::TextDelta { item_key, text } => item_key.len().saturating_add(text.len()),
        ProviderEvent::ToolCallDelta {
            item_key,
            assembled_bytes,
        } => item_key
            .len()
            .saturating_add(std::mem::size_of_val(assembled_bytes)),
        ProviderEvent::ToolCallReady(candidate) => candidate
            .item_key()
            .len()
            .saturating_add(candidate.provider_ref().len())
            .saturating_add(candidate.tool_name().len())
            .saturating_add(candidate.arguments_json().len()),
        ProviderEvent::ReasoningDelta { text } => text.len(),
        ProviderEvent::Retrying { .. } => 32,
        ProviderEvent::Failed(error) => error.message().len(),
        ProviderEvent::Usage(_) => std::mem::size_of::<Usage>(),
        ProviderEvent::TurnFinished(finished) => finished
            .continuation()
            .map_or(0, |continuation| continuation.bytes().len()),
    }
}
pub(super) fn control_event_bytes(event: &RunEvent) -> usize {
    let payload_bytes = match event.payload() {
        EventPayload::RunStarted { request } => request.as_str().len(),
        EventPayload::UserSteered { request, text } => request.as_str().len() + text.len(),
        EventPayload::ChildDelivered(result) => {
            result.parent().as_str().len()
                + result.job().as_str().len()
                + result.status().as_str().len()
                + result.text().len()
        }
        EventPayload::AssistantTextDelta(text) | EventPayload::AssistantReasoningDelta(text) => {
            text.turn.as_str().len() + text.item_key.len() + text.text.len()
        }
        EventPayload::ContextReduced {
            method,
            removed_items: _,
            retained_items: _,
            item_limit: _,
            retained_bytes: _,
            byte_limit: _,
        } => method.as_str().len() + 5 * std::mem::size_of::<usize>(),
        EventPayload::ModelRequestStarted { turn, .. } => turn.as_str().len() + 64,
        EventPayload::ModelRequestFinished { turn, .. }
        | EventPayload::ModelResponseDiscarded { turn, .. }
        | EventPayload::ModelRequestRetrying { turn, .. } => turn.as_str().len() + 32,
        EventPayload::ToolCallPreview { item_key } => item_key.len(),
        EventPayload::ApprovalRequired(notice) => {
            notice.approval.as_str().len()
                + notice.call.as_str().len()
                + notice.summary.len()
                + notice.scope_summary.len()
                + notice.args_preview.as_ref().map_or(0, String::len)
                + notice.session_directory.as_ref().map_or(0, String::len)
        }
        EventPayload::ToolStarted(info) => {
            info.call.as_str().len()
                + info.tool.name().len()
                + info.args_preview.as_ref().map_or(0, String::len)
        }
        EventPayload::ToolOutput(progress) => progress.call.as_str().len() + progress.preview.len(),
        EventPayload::ToolFinished(info) => info.call.as_str().len() + info.outcome.content().len(),
        EventPayload::UsageUpdated(_) => 16,
        EventPayload::RunFinished(finished) => {
            finished.error().map_or(0, |error| error.message().len())
                + finished
                    .persistence_error()
                    .map_or(0, |error| error.message().len())
        }
    };
    // Include a fixed allowance for the event/envelope and owned collection
    // bookkeeping; variable text is counted at its actual UTF-8 byte length.
    payload_bytes.saturating_add(128)
}
pub(super) fn control_outbox_fits(
    event_count: usize,
    retained_bytes: usize,
    next_bytes: usize,
    terminal: bool,
) -> bool {
    let event_limit = if terminal {
        CONTROL_OUTBOX_EVENT_LIMIT
    } else {
        CONTROL_OUTBOX_EVENT_LIMIT.saturating_sub(1)
    };
    let byte_limit = if terminal {
        CONTROL_OUTBOX_BYTE_LIMIT
    } else {
        CONTROL_OUTBOX_BYTE_LIMIT.saturating_sub(CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES)
    };
    event_count < event_limit && retained_bytes.saturating_add(next_bytes) <= byte_limit
}
pub(super) fn commit_sequence(active: &mut ActiveRun, seq: EventSequence) {
    if let Some(next) = nxa_core::commands::checked_next_sequence(seq) {
        active.next_seq = next;
        active.last_seq = Some(seq);
    } else {
        // The delivered `u64::MAX` event is the last sequence the run can
        // ever assign: record it, report truncation, and refuse every later
        // emit so the final value is never reused (frontends reject
        // duplicates, which would otherwise repeat forever).
        active.last_seq = Some(seq);
        active.data_dropped = true;
        active.sequence_exhausted = true;
    }
}
/// Flushes coalesced text as one sequenced data event. A full or closed data
/// channel drops presentation traffic without consuming a sequence number,
/// so delivered sequences stay gap-free; control flow continues.
pub(super) fn flush_text(shared: &Arc<Shared>, active: &mut ActiveRun) {
    if active.sequence_exhausted {
        active.pending_text = None;
        active.data_dropped = true;
        return;
    }
    let Some(fragment) = active.pending_text.take() else {
        return;
    };
    let seq = active.next_seq;
    let event = run_event(active, seq, EventPayload::AssistantTextDelta(fragment));
    match shared.data_tx.try_reserve() {
        Ok(permit) => {
            if let Some(observer) = &active.observer {
                observer(&event);
            }
            permit.send(event);
            commit_sequence(active, seq);
        }
        Err(_) => active.data_dropped = true,
    }
}
/// Emits one data event after flushing coalesced text, preserving order.
pub(super) fn emit_data(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    payload: EventPayload,
) {
    if &active.run != run {
        return;
    }
    if active.sequence_exhausted {
        active.pending_text = None;
        active.data_dropped = true;
        return;
    }
    flush_text(shared, active);
    let seq = active.next_seq;
    match shared.data_tx.try_reserve() {
        Ok(permit) => {
            let event = run_event(active, seq, payload);
            if let Some(observer) = &active.observer {
                observer(&event);
            }
            permit.send(event);
            commit_sequence(active, seq);
        }
        Err(_) => active.data_dropped = true,
    }
}
pub(super) fn emit_reasoning(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    turn: &TurnId,
    text: &str,
) {
    if !shared.live_reasoning.load(Ordering::SeqCst) {
        return;
    }
    let mut start = 0;
    while start < text.len() {
        let mut end = (start + MAX_TEXT_FRAGMENT_BYTES).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if let Ok(fragment) = AssistantText::new(turn.clone(), "reasoning", &text[start..end]) {
            emit_data(
                shared,
                active,
                run,
                EventPayload::AssistantReasoningDelta(fragment),
            );
        } else {
            active.data_dropped = true;
            return;
        }
        start = end;
    }
}
/// Buffers one text fragment, coalescing with the adjacent same-item tail.
/// Batching never crosses turn, item, or lifecycle boundaries.
pub(super) fn buffer_text(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    fragment: AssistantText,
) {
    if &active.run != run {
        return;
    }
    let Some(tail) = active.pending_text.take() else {
        active.pending_text = Some(fragment);
        return;
    };
    if tail.turn == fragment.turn && tail.item_key == fragment.item_key {
        let merged_text = format!("{}{}", tail.text, fragment.text);
        match AssistantText::new(tail.turn.clone(), tail.item_key.clone(), merged_text) {
            Ok(merged) => active.pending_text = Some(merged),
            Err(_) => {
                emit_data(shared, active, run, EventPayload::AssistantTextDelta(tail));
                active.pending_text = Some(fragment);
            }
        }
        return;
    }
    emit_data(shared, active, run, EventPayload::AssistantTextDelta(tail));
    active.pending_text = Some(fragment);
}
pub(super) fn buffer_text_fragments(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    turn: &TurnId,
    item_key: &str,
    text: &str,
) {
    let mut start = 0;
    while start < text.len() {
        let mut end = (start + MAX_TEXT_FRAGMENT_BYTES).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        match AssistantText::new(turn.clone(), item_key, &text[start..end]) {
            Ok(fragment) => buffer_text(shared, active, run, fragment),
            Err(_) => {
                active.data_dropped = true;
                return;
            }
        }
        start = end;
    }
}
/// Publishes one control event with a contiguous per-run sequence committed
/// only after a successful enqueue or a committed outbox entry. A full
/// channel buffers into the bounded outbox (retained ownership until
/// drained); a closed channel is classified separately and never reported as
/// saturation.
pub(super) fn emit_control(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    payload: EventPayload,
) -> ControlOutcome {
    if &active.run != run {
        return ControlOutcome::Closed;
    }
    if active.sequence_exhausted {
        active.pending_text = None;
        active.data_dropped = true;
        return ControlOutcome::Closed;
    }
    debug_assert!(crate::transport::is_control_payload(&payload));
    flush_text(shared, active);
    let seq = active.next_seq;
    let event = run_event(active, seq, payload);
    let observed = active.observer.as_ref().map(|sink| (sink, event.clone()));
    let outcome = deliver_control(shared, event);
    if matches!(outcome, ControlOutcome::Sent | ControlOutcome::Buffered) {
        if let Some((sink, event)) = observed {
            sink(&event);
        }
        commit_sequence(active, seq);
    }
    outcome
}
pub(super) fn publish_usage(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    usage: Usage,
    update_count: &mut usize,
    throttle: bool,
) {
    active.last_usage = Some(usage);
    if active.published_usage == Some(usage)
        || (throttle && *update_count >= PROVISIONAL_USAGE_UPDATE_LIMIT)
    {
        return;
    }
    let outcome = emit_control(shared, active, run, EventPayload::UsageUpdated(usage));
    apply_control_outcome(active, outcome);
    if matches!(outcome, ControlOutcome::Sent | ControlOutcome::Buffered) {
        active.published_usage = Some(usage);
        if throttle {
            *update_count += 1;
        }
    }
}
pub(super) fn deliver_control(shared: &Arc<Shared>, event: RunEvent) -> ControlOutcome {
    if shared.control_closed.load(Ordering::SeqCst) || shared.control_tx.is_closed() {
        shared.control_closed.store(true, Ordering::SeqCst);
        return ControlOutcome::Closed;
    }
    let terminal = event.is_terminal();
    if !terminal && shared.control_exhausted.load(Ordering::SeqCst) {
        return ControlOutcome::Exhausted;
    }
    let mut outbox = shared.outbox.lock().expect("control outbox readable");
    if shared.control_closed.load(Ordering::SeqCst) || shared.control_tx.is_closed() {
        shared.control_closed.store(true, Ordering::SeqCst);
        return ControlOutcome::Closed;
    }
    // Count includes the flusher's in-flight event until it enters the
    // channel. New events must not bypass either queued or in-flight work.
    if shared.outbox_events.load(Ordering::SeqCst) == 0 {
        match shared.control_tx.try_reserve() {
            Ok(permit) => {
                permit.send(event);
                return ControlOutcome::Sent;
            }
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Closed(_)) => {
                shared.control_closed.store(true, Ordering::SeqCst);
                return ControlOutcome::Closed;
            }
        }
    }
    let bytes = control_event_bytes(&event);
    let retained = shared.outbox_bytes.load(Ordering::SeqCst);
    let retained_events = shared.outbox_events.load(Ordering::SeqCst);
    if !control_outbox_fits(retained_events, retained, bytes, terminal) {
        if terminal {
            return ControlOutcome::Exhausted;
        }
        shared.control_exhausted.store(true, Ordering::SeqCst);
        return ControlOutcome::Exhausted;
    }
    shared.outbox_bytes.fetch_add(bytes, Ordering::SeqCst);
    shared.outbox_events.fetch_add(1, Ordering::SeqCst);
    outbox.push_back(event);
    drop(outbox);
    ensure_flusher(shared);
    ControlOutcome::Buffered
}
pub(super) fn apply_control_outcome(active: &mut ActiveRun, outcome: ControlOutcome) {
    match outcome {
        ControlOutcome::Sent | ControlOutcome::Buffered => return,
        ControlOutcome::Closed => {
            active.delivery_closed = true;
            return;
        }
        ControlOutcome::Exhausted => {
            active.data_dropped = true;
            active
                .force_terminal
                .get_or_insert(RunOutcome::LimitReached);
            active.terminal.get_or_insert(RunOutcome::LimitReached);
            active.terminal_error.get_or_insert_with(|| {
                runtime_error(
                    ErrorCategory::ResourceLimit,
                    "control event budget exhausted",
                )
            });
        }
    }
    active.token.cancel();
    active.wake.notify_one();
}
pub(super) fn apply_required_control_outcome(active: &mut ActiveRun, outcome: ControlOutcome) {
    apply_control_outcome(active, outcome);
    if outcome == ControlOutcome::Closed {
        active.force_terminal.get_or_insert(RunOutcome::Cancelled);
    }
}
pub(super) fn ensure_flusher(shared: &Arc<Shared>) {
    // A disconnected receiver is a permanent transport failure. Retained
    // events remain available for honest run state/finalization, but retrying
    // them cannot make progress and would create a busy reschedule loop.
    if shared.control_closed.load(Ordering::SeqCst) {
        return;
    }
    if shared.flushing.swap(true, Ordering::SeqCst) {
        return;
    }
    let shared = shared.clone();
    tokio::spawn(async move { flush_control(shared).await });
}
pub(super) async fn flush_control(shared: Arc<Shared>) {
    loop {
        let next = {
            let mut outbox = shared.outbox.lock().expect("control outbox readable");
            outbox.pop_front()
        };
        let Some(event) = next else {
            break;
        };
        match shared.control_tx.reserve().await {
            Ok(permit) => {
                let terminal = event.is_terminal();
                let event_bytes = control_event_bytes(&event);
                permit.send(event);
                shared.outbox_bytes.fetch_sub(event_bytes, Ordering::SeqCst);
                shared.outbox_events.fetch_sub(1, Ordering::SeqCst);
                if terminal {
                    let mut state = shared.state.lock().await;
                    if let Some(last) = state.last.as_mut() {
                        last.terminal_delivered = true;
                    }
                }
            }
            Err(_) => {
                shared.control_closed.store(true, Ordering::SeqCst);
                {
                    let mut outbox = shared.outbox.lock().expect("control outbox readable");
                    let queued_bytes = outbox.iter().map(control_event_bytes).sum::<usize>();
                    let queued_events = outbox.len();
                    outbox.clear();
                    shared.outbox_bytes.fetch_sub(
                        queued_bytes.saturating_add(control_event_bytes(&event)),
                        Ordering::SeqCst,
                    );
                    shared
                        .outbox_events
                        .fetch_sub(queued_events.saturating_add(1), Ordering::SeqCst);
                }
                let mut state = shared.state.lock().await;
                if let Some(last) = state.last.as_mut() {
                    last.terminal_delivered = false;
                    last.truncated = true;
                }
                break;
            }
        }
    }
    shared.flushing.store(false, Ordering::SeqCst);
    if !shared.control_closed.load(Ordering::SeqCst)
        && !shared
            .outbox
            .lock()
            .expect("control outbox readable")
            .is_empty()
    {
        ensure_flusher(&shared);
    }
}
