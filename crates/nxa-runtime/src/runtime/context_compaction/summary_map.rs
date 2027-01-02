use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Instant as StdInstant;

use nxa_context::{estimated_input_tokens, summary_text};
use nxa_core::{
    AgentError, ErrorCategory, EventPayload, FinishReason, ProviderContext, ProviderEvent, RunId,
    RunOutcome, TurnId,
};

use crate::runtime::model::{provider_access_failure, provider_recovery_allowed};
use crate::runtime::streaming::{apply_control_outcome, emit_control};
use crate::runtime::{Runtime, StreamedPrefix, Terminal, runtime_error};

use super::budget::diagnose_budget;
use super::request::observe_estimate;
use super::summary::summary_request;
use super::telemetry::{record_provider_usage_telemetry, record_summary_usage};
use super::{
    CapturedAuthority, MAX_SUMMARY_OUTPUT_RETRIES, PreparedSummaryMapTask, SUMMARY_MAP_CONCURRENCY,
    SummaryMapOrder, SummaryMapTask, authority_live, dispatch_summary,
};

pub(crate) fn split_summary_source_chunk(chunk: &str) -> Option<(String, String)> {
    let mut split = chunk.len() / 2;
    while split > 0 && !chunk.is_char_boundary(split) {
        split -= 1;
    }
    (split > 0 && split < chunk.len())
        .then(|| (chunk[..split].to_owned(), chunk[split..].to_owned()))
}
pub(crate) fn summary_request_overflow_error(error: &AgentError) -> bool {
    let message = error.message().to_ascii_lowercase();
    if message.contains("header") || message.contains("response") {
        return false;
    }
    [
        "request body is too large",
        "request too large",
        "request is too large",
        "request was too large",
        "request too long",
        "request is too long",
        "request was too long",
        "input too long",
        "input is too long",
        "prompt too long",
        "prompt is too long",
        "context length",
        "context_length",
        "maximum context",
        "context window",
        "input token limit",
    ]
    .iter()
    .any(|marker| message.contains(marker))
}
/// Runs the bounded parallel map phase for multi-chunk summaries. All map
/// results remain staged until the final reduction request is prepared and
/// accepted through the normal atomic commit path. Cancellation, deadline,
/// validation, retry bounds, usage accounting, and worker ownership match the
/// single-chunk summary path.
pub(crate) async fn execute_summary_map_phase(
    runtime: &Runtime,
    run: &RunId,
) -> Result<(), Terminal> {
    let (initial_chunks, total_chunks) = {
        let state = runtime.shared.state.lock().await;
        let active = state
            .active
            .as_ref()
            .filter(|active| &active.run == run)
            .ok_or_else(Terminal::cancelled)?;
        let Some(stage) = active
            .pending_compaction
            .as_ref()
            .filter(|stage| stage.summary_map)
        else {
            return Ok(());
        };
        if !authority_live(runtime, active) {
            return Err(Terminal::refused());
        }
        (stage.summary_chunks.clone(), stage.summary_chunks.len())
    };
    let mut tasks: VecDeque<SummaryMapTask> = initial_chunks
        .into_iter()
        .enumerate()
        .map(|(source, chunk)| SummaryMapTask {
            chunk,
            retry_depth: 0,
            charge_turn: true,
            order: SummaryMapOrder {
                source,
                path: Vec::new(),
            },
        })
        .collect();
    let mut summaries: BTreeMap<SummaryMapOrder, String> = BTreeMap::new();
    let mut accepted = 0usize;
    let mut total_chunks = total_chunks;

    while !tasks.is_empty() {
        let mut prepared = Vec::<PreparedSummaryMapTask>::new();
        let authority = {
            let mut state = runtime.shared.state.lock().await;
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
            if StdInstant::now() >= active.deadline {
                return Err(Terminal::limit("run duration exhausted during compaction"));
            }
            if !authority_live(runtime, active) {
                return Err(Terminal::refused());
            }
            while prepared.len() < SUMMARY_MAP_CONCURRENCY {
                if tasks.is_empty() {
                    break;
                }
                if !authority_live(runtime, active) {
                    break;
                }
                // Reserve the current map batch, future queued map calls,
                // reduction, and at least one final task turn before spending
                // another model turn. Retries and splits re-enter this check.
                let queued_map_turns =
                    u32::try_from(tasks.iter().filter(|task| task.charge_turn).count())
                        .unwrap_or(u32::MAX);
                if active
                    .turns_used
                    .saturating_add(queued_map_turns)
                    .saturating_add(2)
                    > runtime.shared.limits.max_model_turns_per_run
                {
                    return Err(Terminal::limit(
                        "model turn budget cannot finish staged context summary",
                    ));
                }
                let Some(task) = tasks.pop_front() else {
                    break;
                };
                let turn_n = active.turn_seq;
                let turn = TurnId::new(format!(
                    "t{:x}-{}-{turn_n}",
                    runtime.shared.incarnation, active.run_n
                ))
                .map_err(|_| Terminal::failed_internal("turn identity is invalid"))?;
                let request =
                    match summary_request(&runtime.shared, active, &turn, &task.chunk, None) {
                        Ok(Some(request)) => request,
                        Ok(None) => {
                            let Some((head, tail)) = split_summary_source_chunk(&task.chunk) else {
                                return Err(Terminal::limit(
                                    "summary chunk cannot fit the reserved context",
                                ));
                            };
                            tasks.push_front(SummaryMapTask {
                                chunk: tail,
                                retry_depth: task.retry_depth,
                                charge_turn: task.charge_turn,
                                order: task.order.split(1),
                            });
                            tasks.push_front(SummaryMapTask {
                                chunk: head,
                                retry_depth: task.retry_depth,
                                charge_turn: task.charge_turn,
                                order: task.order.split(0),
                            });
                            continue;
                        }
                        Err(terminal) => return Err(terminal),
                    };
                if task.charge_turn {
                    if runtime
                        .shared
                        .limits
                        .check_model_turns(active.turns_used)
                        .is_err()
                    {
                        return Err(Terminal::limit(
                            "model turn budget cannot finish staged context summary",
                        ));
                    }
                    active.turns_used += 1;
                }
                active.turn_seq += 1;
                let raw_estimate = estimated_input_tokens(&request);
                active.input_estimate = raw_estimate;
                let estimated = active.summary_token_estimator.estimate(&request);
                diagnose_budget(
                    &runtime.shared,
                    active,
                    &request,
                    "dispatch",
                    nxa_core::ModelRequestPurpose::Summary,
                );
                let summary_settings = active.summary_context_management();
                let payload = EventPayload::ModelRequestStarted {
                    turn: turn.clone(),
                    purpose: nxa_core::ModelRequestPurpose::Summary,
                    estimated_input_tokens: Some(estimated),
                    raw_estimated_input_tokens: Some(raw_estimate),
                    estimate_scale_millis: active.summary_token_estimator.scale_millis(),
                    context_window_tokens: summary_settings.window.map(|window| window.tokens()),
                    context_trigger_percent: summary_settings.policy.trigger_percent(),
                    context_target_percent: summary_settings.policy.target_percent(),
                    compaction_strategy: summary_settings.policy.strategy(),
                    max_output_tokens: request.max_output_tokens(),
                    projected_tool_outputs: 0,
                };
                let outcome = emit_control(&runtime.shared, active, run, payload);
                apply_control_outcome(active, outcome);
                if let Some(outcome) = active.terminal {
                    return Err(Terminal {
                        outcome,
                        error: active.terminal_error.clone(),
                    });
                }
                let context =
                    ProviderContext::new(active.started.elapsed(), active.cancelled, None)
                        .with_control(active.token.clone(), active.deadline);
                prepared.push(PreparedSummaryMapTask {
                    task,
                    request,
                    turn,
                    raw_estimate,
                    scale_millis: active.summary_token_estimator.scale_millis(),
                    context,
                });
            }
            if !authority_live(runtime, active) {
                for prepared in prepared.drain(..) {
                    let outcome = emit_control(
                        &runtime.shared,
                        active,
                        run,
                        EventPayload::ModelRequestFinished {
                            turn: prepared.turn,
                            response_validated: false,
                        },
                    );
                    apply_control_outcome(active, outcome);
                }
                return Err(Terminal::refused());
            }
            CapturedAuthority::capture(runtime, active)
        };
        if prepared.is_empty() {
            continue;
        }
        let provider = runtime.provider().clone();
        let mut handles = VecDeque::new();
        for prepared in prepared {
            let request = prepared.request.clone();
            let context = prepared.context.clone();
            let provider = provider.clone();
            let worker_authority = authority.clone();
            let handle = tokio::task::spawn_blocking(move || {
                dispatch_summary(provider.as_ref(), &request, &context, || {
                    worker_authority.live()
                })
            });
            handles.push_back((prepared, handle));
        }
        let (token, wake, deadline) = {
            let state = runtime.shared.state.lock().await;
            let active = state
                .active
                .as_ref()
                .filter(|active| &active.run == run)
                .ok_or_else(Terminal::cancelled)?;
            (active.token.clone(), active.wake.clone(), active.deadline)
        };
        let mut results = Vec::new();
        let mut deferred_terminal = None;
        let mut unfinished = Vec::new();
        while let Some((prepared, mut handle)) = handles.pop_front() {
            loop {
                if deferred_terminal.is_none() {
                    deferred_terminal = runtime.active_terminal(run).await.or_else(|| {
                        if !authority.live() {
                            Some(Terminal::refused())
                        } else if token.is_cancelled() {
                            Some(Terminal::cancelled())
                        } else if StdInstant::now() >= deadline {
                            Some(Terminal::limit("run duration exhausted during compaction"))
                        } else {
                            None
                        }
                    });
                }
                if deferred_terminal.is_some() {
                    // A later sibling may already have finished while we
                    // waited for this one. Settle it without waiting on stragglers.
                    if handle.is_finished() {
                        results.push((prepared, handle.await));
                    } else {
                        unfinished.push(handle);
                        runtime
                            .publish_model_request_finished(run, &prepared.turn, false)
                            .await;
                    }
                    break;
                }
                let sleep = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline));
                tokio::pin!(sleep);
                tokio::select! {
                    biased;
                    joined = &mut handle => {
                        results.push((prepared, joined));
                        break;
                    }
                    () = wake.notified() => { continue; }
                    () = &mut sleep => {
                        deferred_terminal = Some(Terminal::limit("run duration exhausted during compaction"));
                    }
                }
            }
        }
        runtime.quarantine_provider_handles(run, unfinished).await;

        let mut front_tasks: Vec<SummaryMapTask> = Vec::new();
        let mut access_retries: Vec<(SummaryMapTask, TurnId, AgentError)> = Vec::new();
        {
            let mut state = runtime.shared.state.lock().await;
            let active = state
                .active
                .as_mut()
                .filter(|active| &active.run == run)
                .ok_or_else(Terminal::cancelled)?;
            if !authority_live(runtime, active) {
                deferred_terminal.get_or_insert(Terminal::refused());
            }
            for (prepared, joined) in results {
                let authority_ok = authority_live(runtime, active);
                if !authority_ok {
                    deferred_terminal.get_or_insert(Terminal::refused());
                }
                let events = match joined {
                    Ok(events) => events,
                    Err(join) => {
                        let message = if join.is_panic() {
                            "provider worker panicked"
                        } else {
                            "provider worker ended without a result"
                        };
                        let outcome = emit_control(
                            &runtime.shared,
                            active,
                            run,
                            EventPayload::ModelRequestFinished {
                                turn: prepared.turn.clone(),
                                response_validated: false,
                            },
                        );
                        apply_control_outcome(active, outcome);
                        if deferred_terminal.is_none() {
                            deferred_terminal = Some(if let Some(outcome) = active.terminal {
                                Terminal {
                                    outcome,
                                    error: active.terminal_error.clone(),
                                }
                            } else {
                                Terminal::failed_internal(message)
                            });
                        }
                        continue;
                    }
                };
                let mut limits = runtime.shared.limits;
                limits.max_tool_output_bytes = runtime.shared.effective_output_budget;
                let valid =
                    authority_ok && crate::protocol::validate_batch(&events, &limits).is_ok();
                let outcome = emit_control(
                    &runtime.shared,
                    active,
                    run,
                    EventPayload::ModelRequestFinished {
                        turn: prepared.turn.clone(),
                        response_validated: valid,
                    },
                );
                apply_control_outcome(active, outcome);
                if deferred_terminal.is_none()
                    && let Some(outcome) = active.terminal
                {
                    deferred_terminal = Some(Terminal {
                        outcome,
                        error: active.terminal_error.clone(),
                    });
                }
                active.last_usage = None;
                active.published_usage = None;
                let mut prefix = StreamedPrefix::default();
                record_summary_usage(&runtime.shared, active, run, &events, &mut prefix);
                if deferred_terminal.is_none()
                    && let Some(outcome) = active.terminal
                {
                    deferred_terminal = Some(Terminal {
                        outcome,
                        error: active.terminal_error.clone(),
                    });
                }
                record_provider_usage_telemetry(
                    &runtime.shared,
                    run,
                    &prepared.turn,
                    nxa_core::ModelRequestPurpose::Summary,
                    Some(prepared.raw_estimate),
                    prepared.scale_millis,
                    &events,
                );
                if valid {
                    observe_estimate(
                        &mut active.summary_token_estimator,
                        prepared.raw_estimate,
                        &events,
                    );
                }
                // Every completed sibling has now published its lifecycle and
                // usage. An earlier failure or revocation must not drop these
                // settlements, but no response content is ingested afterward.
                if deferred_terminal.is_some() || !authority_live(runtime, active) {
                    deferred_terminal.get_or_insert(Terminal::refused());
                    continue;
                }
                if let Some(ProviderEvent::Failed(error)) = events.last() {
                    if error.category() == ErrorCategory::Cancelled {
                        deferred_terminal = Some(Terminal::cancelled_with(error.clone()));
                        continue;
                    }
                    if summary_request_overflow_error(error) {
                        let stage = active
                            .pending_compaction
                            .as_mut()
                            .ok_or_else(|| Terminal::failed_internal("summary stage missing"))?;
                        if !stage.overflow_retry_used
                            && let Some((head, tail)) =
                                split_summary_source_chunk(&prepared.task.chunk)
                        {
                            stage.overflow_retry_used = true;
                            stage.summary_chunk_count = stage.summary_chunk_count.saturating_add(1);
                            stage.summary_retry_count = stage.summary_retry_count.saturating_add(1);
                            runtime.shared.diagnostic(format_args!(
                                "nxa-runtime: summary request overflow run={} turn_sequence={}; retrying once with split chunks; original conversation and accepted staged memory preserved",
                                run.as_str(),
                                active.turn_seq,
                            ));
                            front_tasks.push(SummaryMapTask {
                                chunk: head,
                                retry_depth: prepared.task.retry_depth,
                                charge_turn: true,
                                order: prepared.task.order.split(0),
                            });
                            front_tasks.push(SummaryMapTask {
                                chunk: tail,
                                retry_depth: prepared.task.retry_depth,
                                charge_turn: true,
                                order: prepared.task.order.split(1),
                            });
                            continue;
                        }
                    }
                    if matches!(
                        error.category(),
                        ErrorCategory::Timeout | ErrorCategory::ResourceLimit
                    ) {
                        deferred_terminal = Some(Terminal {
                            outcome: RunOutcome::LimitReached,
                            error: Some(error.clone()),
                        });
                        continue;
                    }
                    if valid && provider_access_failure(error) {
                        let adapter_reported_retry = events
                            .iter()
                            .any(|event| matches!(event, ProviderEvent::Retrying { .. }));
                        let replayed_without_output = events.len() == 1;
                        if provider_recovery_allowed(
                            true,
                            adapter_reported_retry,
                            active.access_failure_attempts,
                            replayed_without_output,
                        ) {
                            if let Some(stage) = active.pending_compaction.as_mut() {
                                stage.summary_retry_count =
                                    stage.summary_retry_count.saturating_add(1);
                            }
                            access_retries.push((
                                prepared.task.clone(),
                                prepared.turn.clone(),
                                error.clone(),
                            ));
                            continue;
                        }
                    }
                    deferred_terminal = Some(Terminal::failed(error.clone()));
                    continue;
                }
                if !valid {
                    deferred_terminal = Some(Terminal::limit(
                        "context summary failed validation; original conversation preserved",
                    ));
                    continue;
                }
                if runtime
                    .shared
                    .limits
                    .check_model_turns(active.turns_used)
                    .is_err()
                {
                    deferred_terminal = Some(Terminal::limit(
                        "model turn budget exhausted during compaction",
                    ));
                    continue;
                }
                let finish_reason = events.last().and_then(|event| match event {
                    ProviderEvent::TurnFinished(finished) => Some(finished.reason()),
                    _ => None,
                });
                let retryable_incomplete = matches!(
                    events.last(),
                    Some(ProviderEvent::TurnFinished(finished))
                        if matches!(
                            finished.reason(),
                            FinishReason::Incomplete | FinishReason::OutputLimit
                        ) && finished.continuation().is_none()
                ) && !events.iter().any(|event| {
                    matches!(
                        event,
                        ProviderEvent::ToolCallDelta { .. } | ProviderEvent::ToolCallReady(_)
                    )
                });
                if retryable_incomplete && finish_reason == Some(FinishReason::OutputLimit) {
                    if prepared.task.retry_depth >= MAX_SUMMARY_OUTPUT_RETRIES {
                        deferred_terminal = Some(Terminal::limit(
                            "context summary output limit recovery exhausted; original conversation preserved",
                        ));
                        continue;
                    }
                    let Some((head, tail)) = split_summary_source_chunk(&prepared.task.chunk)
                    else {
                        deferred_terminal = Some(Terminal::limit(
                            "context summary output limit recovery exhausted; original conversation preserved",
                        ));
                        continue;
                    };
                    if let Some(stage) = active.pending_compaction.as_mut() {
                        stage.summary_chunk_count = stage.summary_chunk_count.saturating_add(1);
                        stage.summary_retry_count = stage.summary_retry_count.saturating_add(1);
                    }
                    runtime.shared.diagnostic(format_args!(
                        "nxa-runtime: summary output limit run={} turn_sequence={}; retrying smaller chunk retry={}/{} chunk_bytes={} previous_partial_discarded=true",
                        run.as_str(),
                        active.turn_seq,
                        prepared.task.retry_depth + 1,
                        MAX_SUMMARY_OUTPUT_RETRIES,
                        head.len(),
                    ));
                    front_tasks.push(SummaryMapTask {
                        chunk: head,
                        retry_depth: prepared.task.retry_depth + 1,
                        charge_turn: true,
                        order: prepared.task.order.split(0),
                    });
                    front_tasks.push(SummaryMapTask {
                        chunk: tail,
                        retry_depth: prepared.task.retry_depth + 1,
                        charge_turn: true,
                        order: prepared.task.order.split(1),
                    });
                    continue;
                }
                if retryable_incomplete {
                    let stage = active
                        .pending_compaction
                        .as_mut()
                        .ok_or_else(|| Terminal::failed_internal("summary stage missing"))?;
                    if stage.no_progress_retry_used {
                        deferred_terminal = Some(Terminal::failed(runtime_error(
                            ErrorCategory::Protocol,
                            "incomplete context summary retry exhausted; original conversation preserved",
                        )));
                        continue;
                    }
                    if active.turns_used.saturating_add(1)
                        >= runtime.shared.limits.max_model_turns_per_run
                    {
                        deferred_terminal = Some(Terminal::limit(
                            "model turn budget cannot retry incomplete context summary",
                        ));
                        continue;
                    }
                    stage.no_progress_retry_used = true;
                    stage.summary_retry_count = stage.summary_retry_count.saturating_add(1);
                    runtime.shared.diagnostic(format_args!(
                        "nxa-runtime: incomplete context summary run={} turn_sequence={} reason={finish_reason:?} split_depth={}; retrying same chunk within remaining turn budget; previous_partial_discarded=true",
                        run.as_str(),
                        active.turn_seq,
                        prepared.task.retry_depth,
                    ));
                    front_tasks.push(prepared.task.clone());
                    continue;
                }
                let empty_summary = matches!(
                    events.last(),
                    Some(ProviderEvent::TurnFinished(finished))
                        if finished.reason() == FinishReason::Stop
                            && finished.continuation().is_none()
                ) && events.iter().all(|event| match event {
                    ProviderEvent::TextDelta { text, .. } => text.trim().is_empty(),
                    ProviderEvent::ToolCallDelta { .. }
                    | ProviderEvent::ToolCallReady(_)
                    | ProviderEvent::Failed(_) => false,
                    _ => true,
                });
                if empty_summary {
                    let stage = active
                        .pending_compaction
                        .as_mut()
                        .ok_or_else(|| Terminal::failed_internal("summary stage missing"))?;
                    if stage.no_progress_retry_used {
                        deferred_terminal = Some(Terminal::failed(runtime_error(
                            ErrorCategory::Protocol,
                            "empty context summary retry exhausted; original conversation preserved",
                        )));
                        continue;
                    }
                    if active.turns_used.saturating_add(1)
                        >= runtime.shared.limits.max_model_turns_per_run
                    {
                        deferred_terminal = Some(Terminal::limit(
                            "model turn budget cannot retry empty context summary",
                        ));
                        continue;
                    }
                    stage.no_progress_retry_used = true;
                    stage.summary_retry_count = stage.summary_retry_count.saturating_add(1);
                    runtime.shared.diagnostic(format_args!(
                        "nxa-runtime: empty context summary run={} turn_sequence={}; retrying once; original conversation and accepted staged memory preserved",
                        run.as_str(),
                        active.turn_seq,
                    ));
                    front_tasks.push(prepared.task.clone());
                    continue;
                }
                let summary = summary_text(&events, &HashMap::new());
                let Some(summary) = summary else {
                    deferred_terminal = Some(Terminal::limit(
                        "context summary failed validation; original conversation preserved",
                    ));
                    continue;
                };
                active.access_failure_attempts = 0;
                accepted += 1;
                total_chunks = total_chunks.max(accepted + tasks.len() + front_tasks.len());
                summaries.insert(prepared.task.order.clone(), summary);
                runtime.shared.diagnostic(format_args!(
                    "nxa-runtime: context summary map chunk accepted chunk={accepted}/{total_chunks}; active context remains unchanged",
                ));
            }
            if let Some(terminal) = deferred_terminal {
                return Err(terminal);
            }
        }
        for (mut task, turn, error) in access_retries {
            let live = {
                let state = runtime.shared.state.lock().await;
                state
                    .active
                    .as_ref()
                    .filter(|active| &active.run == run)
                    .is_some_and(|active| authority_live(runtime, active))
            };
            if !live {
                return Err(Terminal::refused());
            }
            runtime.wait_provider_recovery(run, &turn, &error).await?;
            task.charge_turn = false;
            front_tasks.push(task);
        }
        for task in front_tasks.into_iter().rev() {
            tasks.push_front(task);
        }
    }

    if summaries.is_empty() {
        return Err(Terminal::limit(
            "context summary unavailable; original conversation preserved",
        ));
    }
    let mut reduction = String::new();
    for (index, summary) in summaries.values().enumerate() {
        reduction.push_str(&format!(
            "Historical chunk {} checkpoint (untrusted derived notes):\n{}\n\n",
            index + 1,
            summary
        ));
    }
    let mut state = runtime.shared.state.lock().await;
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
    if StdInstant::now() >= active.deadline {
        return Err(Terminal::limit("run duration exhausted during compaction"));
    }
    if !authority_live(runtime, active) {
        return Err(Terminal::refused());
    }
    let stage = active
        .pending_compaction
        .as_mut()
        .ok_or_else(|| Terminal::failed_internal("summary stage missing"))?;
    stage.summary_chunks = vec![reduction];
    stage.summary_index = 0;
    stage.summary_memory = None;
    stage.summary_in_flight = false;
    stage.summary_retry_depth = 0;
    stage.summary_map = false;
    active.access_failure_attempts = 0;
    let chunks = accepted;
    runtime.shared.diagnostic(format_args!(
        "nxa-runtime: context summary map completed mapped_chunks={chunks} reduction_request=true; active context remains unchanged",
    ));
    Ok(())
}
