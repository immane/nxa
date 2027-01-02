use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant as StdInstant};

use nxa_context::{
    estimated_input_tokens, needs_compaction, plan_summary_reduction_with_retention,
    project_reasoning_replay, summary_text,
};
use nxa_core::{
    CancellationToken, ContextCompactionStrategy, EventPayload, ModelContextItem, ProviderContext,
    ProviderEvent, RunId, TurnId,
};
use tokio::task::JoinHandle;

use crate::runtime::session::source_is_archived;
use crate::runtime::streaming::{apply_control_outcome, emit_control};
use crate::runtime::{ActiveRun, Runtime, Shared, StreamedPrefix, Terminal};

use super::budget::{diagnose_budget, over_byte_budget};
use super::request::{
    estimate, estimate_projected_items, observe_estimate, retained_request_for_items,
};
use super::retention::{compaction_target, summary_recent_retention};
use super::summary::{commit, summary_request, summary_source_chunks};
use super::telemetry::{record_provider_usage_telemetry, record_summary_usage};
use super::{
    CapturedAuthority, HeldSummary, PendingCompaction, authority_live,
    configured_summary_output_cap, dispatch_summary,
};

pub(crate) fn finish_background_summary(
    active: &mut ActiveRun,
) -> Option<(TurnId, Option<JoinHandle<Vec<ProviderEvent>>>)> {
    let held = active.background_summary.take()?;
    held.cancel.cancel();
    if held.handle.is_none() && held.completed_summary.is_some() {
        // The finished lifecycle event was already published when the worker
        // was joined; cleanup must not mark the same turn failed again.
        return None;
    }
    Some((held.turn, held.handle))
}
pub(crate) fn held_summary_matches(active: &ActiveRun, held: &HeldSummary) -> bool {
    // A provider continuation commits to its exact previously sent transcript.
    // Any replacement summary would invalidate it, so held work is discarded.
    active.continuation.is_none()
        && active.conversation.len() >= held.snapshot_len
        && active.conversation[..held.snapshot_len] == held.snapshot_conversation
        && active.derived_memory == held.snapshot_derived_memory
        && active.profile == held.snapshot_profile
        && active.run_instructions == held.snapshot_instructions
        && active.context_management == held.snapshot_settings
        && active.summary_context_management == held.snapshot_summary_settings
        && active.summary_max_output_tokens == held.snapshot_summary_max_output_tokens
        && active.context_note == held.snapshot_note
}
pub(crate) fn background_pressure_reached(shared: &Shared, active: &ActiveRun) -> bool {
    let Some(window) = active.context_management.window else {
        return false;
    };
    let window_tokens = u64::from(window.tokens());
    let policy = active.context_management.policy;
    let output = active
        .context_management
        .output_reserve_tokens(window_tokens);
    let safety = active
        .context_management
        .compaction_safety_headroom_tokens(window_tokens);
    let archive_available = shared.session_store.is_some()
        && shared
            .tools
            .contains_key(crate::runtime::archive::HOST_ARCHIVE_TOOL);
    let input = match estimate_projected_items(
        shared,
        active,
        &active.conversation,
        active.derived_memory.as_deref(),
        archive_available,
    ) {
        Ok(input) => input,
        Err(_) => return false,
    };
    needs_compaction(
        input,
        window_tokens,
        policy.trigger_percent(),
        output,
        safety,
    ) || input.saturating_add(output) > window_tokens
        || over_byte_budget(active)
}
pub(crate) fn accept_held_summary(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    items: Vec<ModelContextItem>,
    history_len: usize,
    removed: usize,
    summary: &str,
    started_at: Option<StdInstant>,
) -> Result<bool, Terminal> {
    let turn = TurnId::new("context-projection")
        .map_err(|_| Terminal::failed_internal("projection turn identity is invalid"))?;
    let Ok(request) = retained_request_for_items(
        shared,
        active,
        &turn,
        &items,
        Some(summary),
        &active.context_note,
    ) else {
        return Ok(false);
    };
    diagnose_budget(
        shared,
        active,
        &request,
        "summary_candidate",
        nxa_core::ModelRequestPurpose::Task,
    );
    let input = estimate(active, &request);
    let output = active.context_management.window.map_or(0, |window| {
        active
            .context_management
            .output_reserve_tokens(u64::from(window.tokens()))
    });
    let items_fit = request.conversation().len() <= shared.context_items_bound;
    let budget_fits = active
        .context_management
        .window
        .is_none_or(|window| input.saturating_add(output) <= u64::from(window.tokens()));
    if !items_fit || !budget_fits {
        return Ok(false);
    }
    let stage = PendingCompaction {
        items,
        snapshot_len: active.conversation.len(),
        history_len,
        removed,
        summary_chunks: Vec::new(),
        summary_index: 0,
        summary_memory: None,
        summary_in_flight: false,
        summary_retry_depth: 0,
        no_progress_retry_used: false,
        overflow_retry_used: false,
        summary_started_at: started_at,
        summary_chunk_count: 1,
        summary_retry_count: 0,
        summary_map: false,
    };
    commit(shared, active, stage, Some(summary.to_owned()), "summarize")?;
    active.access_failure_attempts = 0;
    Ok(true)
}
pub(crate) fn take_background_summary_for_discard(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
) -> Option<JoinHandle<Vec<ProviderEvent>>> {
    let mut held = active.background_summary.take()?;
    held.cancel.cancel();
    let handle = held.handle.take();
    if handle.is_some() {
        let outcome = emit_control(
            shared,
            active,
            run,
            EventPayload::ModelRequestFinished {
                turn: held.turn,
                response_validated: false,
            },
        );
        apply_control_outcome(active, outcome);
    }
    handle
}
pub(crate) fn start_background_summary_locked(
    runtime: &Runtime,
    active: &mut ActiveRun,
    run: &RunId,
) -> Result<(), Terminal> {
    if !authority_live(runtime, active) {
        return Err(Terminal::refused());
    }
    if active.command_follow_up
        || active.model_hooks_present
        || !active.context_management.background_summary
        || active.pending_compaction.is_some()
        || active.continuation.is_some()
        || active.background_summary.is_some()
    {
        return Ok(());
    }
    let policy = active.context_management.policy;
    if policy.strategy() != ContextCompactionStrategy::Summarize {
        return Ok(());
    }
    let Some(window) = active.context_management.window else {
        return Ok(());
    };
    if !source_is_archived(&runtime.shared, active) {
        return Ok(());
    }
    if active.turns_used.saturating_add(1) >= runtime.shared.limits.max_model_turns_per_run {
        return Ok(());
    }
    let window_tokens = u64::from(window.tokens());
    let trigger = policy.trigger_percent();
    if trigger <= 1 {
        return Ok(());
    }
    let pre_percent = trigger
        .saturating_sub(10)
        .max(policy.target_percent().saturating_add(1))
        .min(trigger.saturating_sub(1));
    if pre_percent == 0 {
        return Ok(());
    }
    let output = active
        .context_management
        .output_reserve_tokens(window_tokens);
    let safety = active
        .context_management
        .compaction_safety_headroom_tokens(window_tokens);
    let trigger_tokens =
        nxa_context::compaction_trigger_tokens(window_tokens, trigger, output, safety);
    let pre_tokens =
        nxa_context::compaction_trigger_tokens(window_tokens, pre_percent, output, safety);
    if pre_tokens >= trigger_tokens {
        return Ok(());
    }
    let archive_available = runtime.shared.session_store.is_some()
        && runtime
            .shared
            .tools
            .contains_key(crate::runtime::archive::HOST_ARCHIVE_TOOL);
    let input = match estimate_projected_items(
        &runtime.shared,
        active,
        &active.conversation,
        active.derived_memory.as_deref(),
        archive_available,
    ) {
        Ok(input) => input,
        Err(_) => return Ok(()),
    };
    if input < pre_tokens
        || input >= trigger_tokens
        || input.saturating_add(output) > window_tokens
        || over_byte_budget(active)
    {
        return Ok(());
    }
    let target = compaction_target(active, window_tokens, policy.target_percent());
    let recent = summary_recent_retention(active, window_tokens, output);
    let memory_allowance = "x".repeat(nxa_context::MAX_MEMORY_BYTES);
    let plan = match plan_summary_reduction_with_retention(
        &active.conversation,
        active.history_len,
        target,
        recent,
        |items| {
            estimate_projected_items(
                &runtime.shared,
                active,
                items,
                Some(&memory_allowance),
                archive_available,
            )
        },
    ) {
        Ok(plan) => plan,
        Err(_) => return Ok(()),
    };
    if plan.removed.is_empty() {
        return Ok(());
    }
    let turn_n = active.turn_seq;
    let turn = TurnId::new(format!(
        "t{:x}-{}-{turn_n}",
        runtime.shared.incarnation, active.run_n
    ))
    .map_err(|_| Terminal::failed_internal("turn identity is invalid"))?;
    let summary_items = project_reasoning_replay(&plan.removed, active.reasoning_replay_policy);
    let summary_settings = active.summary_context_management();
    let full_budget = summary_settings
        .max_conversation_bytes()
        .saturating_sub(256)
        .max(1);
    let full_chunks = summary_source_chunks(&summary_items, full_budget);
    if full_chunks.len() != 1 {
        return Ok(());
    }
    let summary_window_tokens = summary_settings
        .window
        .map(|window| u64::from(window.tokens()));
    let desired_output = summary_window_tokens
        .map(|window| summary_settings.output_reserve_tokens(window))
        .unwrap_or(0)
        .min(configured_summary_output_cap(active));
    let Some(request) = summary_request(
        &runtime.shared,
        active,
        &turn,
        &full_chunks[0],
        active.derived_memory.as_deref(),
    )?
    else {
        return Ok(());
    };
    if let Some(window_tokens) = summary_window_tokens
        && window_tokens >= 16_384
        && active
            .summary_token_estimator
            .estimate(&request)
            .saturating_add(desired_output)
            > window_tokens
    {
        return Ok(());
    }
    if !authority_live(runtime, active) {
        return Err(Terminal::refused());
    }
    active.turn_seq += 1;
    active.turns_used += 1;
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
    if !authority_live(runtime, active) {
        let outcome = emit_control(
            &runtime.shared,
            active,
            run,
            EventPayload::ModelRequestFinished {
                turn: turn.clone(),
                response_validated: false,
            },
        );
        apply_control_outcome(active, outcome);
        return Err(Terminal::refused());
    }
    let cancel = CancellationToken::new();
    let context = ProviderContext::new(active.started.elapsed(), active.cancelled, None)
        .with_control(cancel.clone(), active.deadline);
    let snapshot_conversation = active.conversation.clone();
    let snapshot_len = snapshot_conversation.len();
    let held = HeldSummary {
        snapshot_len,
        snapshot_conversation,
        snapshot_derived_memory: active.derived_memory.clone(),
        snapshot_profile: active.profile.clone(),
        snapshot_instructions: active.run_instructions.clone(),
        snapshot_settings: active.context_management,
        snapshot_summary_settings: active.summary_context_management,
        snapshot_summary_max_output_tokens: active.summary_max_output_tokens,
        snapshot_note: active.context_note.clone(),
        stage_items: plan.items,
        history_len: plan.history_len,
        removed: plan.removed.len(),
        turn: turn.clone(),
        raw_estimate,
        scale_millis: active.summary_token_estimator.scale_millis(),
        cancel,
        handle: None,
        completed_summary: None,
        started_at: StdInstant::now(),
    };
    let provider = runtime.provider().clone();
    let worker_request = request;
    let worker_context = context;
    let worker_authority = CapturedAuthority::capture(runtime, active);
    let handle = tokio::task::spawn_blocking(move || {
        dispatch_summary(provider.as_ref(), &worker_request, &worker_context, || {
            worker_authority.live()
        })
    });
    let mut held = held;
    held.handle = Some(handle);
    active.background_summary = Some(held);
    runtime.shared.diagnostic(format_args!(
        "nxa-runtime: background summary started run={} turn={} estimated_input_tokens={estimated}",
        run.as_str(),
        turn.as_str(),
    ));
    Ok(())
}
/// Polls/completes an opt-in held summary, swaps it in at the trigger when its
/// prefix/model snapshot still matches, or discards it on invalidation.
pub(crate) async fn drive_background_summary(
    runtime: &Runtime,
    run: &RunId,
) -> Result<(), Terminal> {
    // 1. Join a finished background worker if one is ready.
    let finished = {
        let mut state = runtime.shared.state.lock().await;
        let Some(active) = state.active.as_mut().filter(|active| &active.run == run) else {
            return Err(Terminal::cancelled());
        };
        if active.terminal.is_some()
            || active.cancelled
            || active.token.is_cancelled()
            || StdInstant::now() >= active.deadline
        {
            return Ok(());
        }
        if active
            .background_summary
            .as_ref()
            .and_then(|held| held.handle.as_ref())
            .is_some_and(|handle| handle.is_finished())
        {
            active.background_summary.take()
        } else {
            None
        }
    };
    if let Some(mut held) = finished {
        let handle = held.handle.take().expect("finished held summary handle");
        let (joined_ok, events) = match handle.await {
            Ok(events) => (true, events),
            Err(_) => (false, Vec::new()),
        };
        let mut state = runtime.shared.state.lock().await;
        let Some(active) = state.active.as_mut().filter(|active| &active.run == run) else {
            return Err(Terminal::cancelled());
        };
        if active.terminal.is_some()
            || active.cancelled
            || active.token.is_cancelled()
            || StdInstant::now() >= active.deadline
        {
            return Ok(());
        }
        let live = authority_live(runtime, active);
        let mut limits = runtime.shared.limits;
        limits.max_tool_output_bytes = runtime.shared.effective_output_budget;
        let valid = live && joined_ok && crate::protocol::validate_batch(&events, &limits).is_ok();
        let outcome = emit_control(
            &runtime.shared,
            active,
            run,
            EventPayload::ModelRequestFinished {
                turn: held.turn.clone(),
                response_validated: valid,
            },
        );
        apply_control_outcome(active, outcome);
        if let Some(outcome) = active.terminal {
            return Err(Terminal {
                outcome,
                error: active.terminal_error.clone(),
            });
        }
        active.last_usage = None;
        active.published_usage = None;
        let mut prefix = StreamedPrefix::default();
        record_summary_usage(&runtime.shared, active, run, &events, &mut prefix);
        if let Some(outcome) = active.terminal {
            return Err(Terminal {
                outcome,
                error: active.terminal_error.clone(),
            });
        }
        record_provider_usage_telemetry(
            &runtime.shared,
            run,
            &held.turn,
            nxa_core::ModelRequestPurpose::Summary,
            Some(held.raw_estimate),
            held.scale_millis,
            &events,
        );
        if !live || !authority_live(runtime, active) {
            return Err(Terminal::refused());
        }
        if valid {
            observe_estimate(
                &mut active.summary_token_estimator,
                held.raw_estimate,
                &events,
            );
        }
        let summary =
            if joined_ok && valid && !matches!(events.last(), Some(ProviderEvent::Failed(_))) {
                summary_text(&events, &HashMap::new())
            } else {
                None
            };
        if let Some(summary) = summary {
            held.completed_summary = Some(summary);
            if held_summary_matches(active, &held)
                && background_pressure_reached(&runtime.shared, active)
            {
                let summary = held.completed_summary.take().unwrap_or_default();
                let suffix = active.conversation[held.snapshot_len..].to_vec();
                let mut items = held.stage_items.clone();
                items.extend(suffix);
                if accept_held_summary(
                    &runtime.shared,
                    active,
                    items,
                    held.history_len,
                    held.removed,
                    &summary,
                    Some(held.started_at),
                )? {
                    runtime.shared.diagnostic(format_args!(
                        "nxa-runtime: held background summary committed run={} turn={}",
                        run.as_str(),
                        held.turn.as_str(),
                    ));
                    return Ok(());
                }
            } else if held_summary_matches(active, &held)
                && active.context_management.background_summary
                && active.pending_compaction.is_none()
                && active.continuation.is_none()
                && held.completed_summary.is_some()
            {
                active.background_summary = Some(held);
            }
        }
    }

    // 2. Swap an already-completed held summary at the trigger, or discard
    //    a running/held summary whose prefix, model scope, or authority changed.
    let mut discard_handle = None;
    let mut revoked = false;
    {
        let mut state = runtime.shared.state.lock().await;
        let Some(active) = state.active.as_mut().filter(|active| &active.run == run) else {
            return Err(Terminal::cancelled());
        };
        if active.terminal.is_some()
            || active.cancelled
            || active.token.is_cancelled()
            || StdInstant::now() >= active.deadline
        {
            return Ok(());
        }
        if !authority_live(runtime, active) {
            discard_handle = take_background_summary_for_discard(&runtime.shared, active, run);
            revoked = true;
        } else if let Some(held) = active.background_summary.as_ref() {
            let matches = held_summary_matches(active, held);
            let pressure = background_pressure_reached(&runtime.shared, active);
            if held.handle.is_none() && held.completed_summary.is_some() {
                if matches && pressure {
                    let mut held = active
                        .background_summary
                        .take()
                        .expect("held summary exists");
                    let summary = held.completed_summary.take().unwrap_or_default();
                    let suffix = active.conversation[held.snapshot_len..].to_vec();
                    let mut items = held.stage_items.clone();
                    items.extend(suffix);
                    if accept_held_summary(
                        &runtime.shared,
                        active,
                        items,
                        held.history_len,
                        held.removed,
                        &summary,
                        Some(held.started_at),
                    )? {
                        return Ok(());
                    }
                } else if !matches
                    || !active.context_management.background_summary
                    || active.pending_compaction.is_some()
                {
                    active.background_summary = None;
                }
            } else if !matches
                || !active.context_management.background_summary
                || active.pending_compaction.is_some()
                || active.continuation.is_some()
                || pressure
            {
                discard_handle = take_background_summary_for_discard(&runtime.shared, active, run);
            }
        }
    }
    if let Some(mut handle) = discard_handle
        && tokio::time::timeout(Duration::from_millis(100), &mut handle)
            .await
            .is_err()
    {
        runtime.quarantine_provider(run, handle).await;
    }
    if revoked {
        return Err(Terminal::refused());
    }

    // 3. Start a new held summary before the trigger when opted in.
    let mut state = runtime.shared.state.lock().await;
    let Some(active) = state.active.as_mut().filter(|active| &active.run == run) else {
        return Err(Terminal::cancelled());
    };
    if active.terminal.is_some()
        || active.cancelled
        || active.token.is_cancelled()
        || StdInstant::now() >= active.deadline
    {
        return Ok(());
    }
    if !authority_live(runtime, active) {
        return Err(Terminal::refused());
    }
    start_background_summary_locked(runtime, active, run)
}
