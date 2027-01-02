use std::sync::Arc;
use std::time::Instant as StdInstant;

use nxa_context::{
    estimated_input_tokens, needs_compaction, plan_reduction,
    plan_summary_reduction_with_retention, project_reasoning_replay, prune_context_payloads,
};
use nxa_core::{ContextCompactionStrategy, ModelRequest, TurnId};

use crate::runtime::model::context_limit;
use crate::runtime::session::source_is_archived;
use crate::runtime::{ActiveRun, Shared, Terminal};

use super::budget::{diagnose_budget, over_byte_budget};
use super::request::{
    estimate, estimate_projected_items, finalize_task_request, normal_request,
    normal_request_with_memory, preview_old_outputs, preview_request_for_headroom,
    pruned_request_projection, retained_bytes_for_items,
};
use super::retention::{archived_summary_available, compaction_target, summary_recent_retention};
use super::summary::{
    commit, next_summary_request, preferred_summary_chunk_budget, summary_request,
    summary_source_chunks, summary_turn_budget_allows,
};
use super::{
    PendingCompaction, PlannedReduction, PreparedContextRequest, configured_summary_output_cap,
};

#[allow(clippy::too_many_arguments)]
pub(crate) fn stage_planned_reduction(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    turn: &TurnId,
    plan: nxa_context::ReductionPlan,
    estimated_input: u64,
    target: u64,
    window: u64,
    output: u64,
    archived: bool,
    archive_available: bool,
) -> Result<PlannedReduction, Terminal> {
    let policy = active.context_management.policy;
    shared.diagnostic(format_args!(
        "nxa-runtime: context compaction planned estimated_input_tokens={estimated_input} soft_target_tokens={target} hard_byte_limit_bytes={} window_tokens={window} output_reserve_tokens={output} archived={archived} removed_items={} retained_items={}",
        active.context_management.max_conversation_bytes(),
        plan.removed.len(),
        plan.items.len(),
    ));
    if policy.strategy() == ContextCompactionStrategy::Summarize && !plan.removed.is_empty() {
        let over_budget = over_byte_budget(active);
        let minimum_items = if active.continuation.is_some() {
            plan.items.clone()
        } else {
            prune_context_payloads(&plan.items, archive_available).map_err(Terminal::failed)?
        };
        let original_minimum =
            normal_request_with_memory(shared, active, turn, &minimum_items, None).map_err(
                |terminal| {
                    if over_budget {
                        context_limit(active, shared.context_items_bound)
                    } else {
                        terminal
                    }
                },
            )?;
        let minimum = preview_old_outputs(active, original_minimum.clone(), archive_available)?;
        let minimum = if estimate(active, &minimum).saturating_add(output) > window {
            preview_request_for_headroom(active, original_minimum, window, output)?
        } else {
            minimum
        };
        let minimum_input = estimate(active, &minimum);
        diagnose_budget(
            shared,
            active,
            &minimum,
            "protected_floor",
            nxa_core::ModelRequestPurpose::Task,
        );
        if minimum.conversation().len() > shared.context_items_bound
            || minimum_input.saturating_add(output) > window
        {
            shared.diagnostic(format_args!(
                "nxa-runtime: protected context floor exceeds budget estimated_input_tokens={minimum_input} output_reserve_tokens={output} window_tokens={window} retained_items={}; summary call skipped",
                minimum.conversation().len(),
            ));
            return Err(Terminal::limit(
                "protected context cannot fit the configured input and output budget; summary call skipped",
            ));
        }
    }
    let mut stage = PendingCompaction {
        items: plan.items,
        snapshot_len: active.conversation.len(),
        history_len: plan.history_len,
        removed: plan.removed.len(),
        summary_chunks: Vec::new(),
        summary_index: 0,
        summary_memory: None,
        summary_in_flight: false,
        summary_retry_depth: 0,
        no_progress_retry_used: false,
        overflow_retry_used: false,
        summary_started_at: None,
        summary_chunk_count: 1,
        summary_retry_count: 0,
        summary_map: false,
    };
    let removed = plan.removed;
    if stage.removed > 0 {
        if policy.strategy() == ContextCompactionStrategy::Summarize {
            let summary_items = if active.continuation.is_some() {
                removed.clone()
            } else {
                project_reasoning_replay(&removed, active.reasoning_replay_policy)
            };
            let chunk_budget = preferred_summary_chunk_budget(shared, active, turn)?;
            let summary_settings = active.summary_context_management();
            let full_budget = summary_settings
                .max_conversation_bytes()
                .saturating_sub(256)
                .max(1);
            let full_chunks = summary_source_chunks(&summary_items, full_budget);
            let desired_output = summary_settings.window.map_or(0, |window| {
                let window_tokens = u64::from(window.tokens());
                summary_settings
                    .output_reserve_tokens(window_tokens)
                    .min(configured_summary_output_cap(active))
            });
            let full_request = if full_chunks.len() == 1 {
                summary_request(
                    shared,
                    active,
                    turn,
                    &full_chunks[0],
                    active.derived_memory.as_deref(),
                )?
            } else {
                None
            };
            let single_fits = match (summary_settings.window, full_request) {
                (Some(window), Some(request)) => {
                    let window_tokens = u64::from(window.tokens());
                    // Tiny model windows cannot reserve the normal output
                    // budget and meaningful history simultaneously; keep
                    // their established squeeze behavior. Larger windows
                    // must fit the planned output reserve to stay single.
                    window_tokens < 16_384
                        || active
                            .summary_token_estimator
                            .estimate(&request)
                            .saturating_add(desired_output)
                            <= window_tokens
                }
                (None, Some(_)) => true,
                _ => false,
            };
            stage.summary_chunks = if single_fits {
                full_chunks
            } else {
                summary_source_chunks(&summary_items, chunk_budget)
            };
            if stage.summary_chunks.is_empty() {
                return Err(Terminal::limit(
                    "context summary unavailable; original conversation preserved",
                ));
            }
            // Optimized parallel map and background summary workers bypass
            // the per-request hook path; with model gates registered, use the
            // normal sequential summary path so BeforeModelRequest and
            // AfterModelResponse still apply.
            stage.summary_map = stage.summary_chunks.len() > 1 && !active.model_hooks_present;
            stage.summary_started_at = Some(StdInstant::now());
            stage.summary_chunk_count = stage.summary_chunks.len();
            let required_calls = stage
                .summary_chunks
                .len()
                .saturating_add(usize::from(stage.summary_map));
            shared.diagnostic(format_args!(
                "nxa-runtime: context summary split into {} bounded chunks source_bytes={} max_chunk_bytes={chunk_budget} parallel_map={}",
                stage.summary_chunks.len(),
                summary_items
                    .iter()
                    .fold(0usize, |sum, item| sum.saturating_add(item.payload_bytes())),
                stage.summary_map,
            ));
            if !summary_turn_budget_allows(
                active,
                shared.limits.max_model_turns_per_run,
                required_calls,
            ) {
                return Err(Terminal::limit(
                    "model turn budget cannot finish staged context summary",
                ));
            }
            let summary_map = stage.summary_map;
            active.pending_compaction = Some(stage);
            if summary_map {
                return Ok(PlannedReduction::SummaryMapPending);
            }
            return Ok(PlannedReduction::Summary(Box::new(next_summary_request(
                shared, active, turn,
            )?)));
        }
        commit(shared, active, stage, None, "truncate")?;
        return Ok(PlannedReduction::TruncateCommitted);
    }
    Ok(PlannedReduction::NoChange)
}
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn prepare_context_request(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    turn: &TurnId,
) -> Result<ModelRequest, Terminal> {
    match prepare_context_request_inner(shared, active, turn)? {
        PreparedContextRequest::Request(request) => Ok(*request),
        PreparedContextRequest::SummaryMapPending => next_summary_request(shared, active, turn),
    }
}
pub(crate) fn prepare_context_request_inner(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    turn: &TurnId,
) -> Result<PreparedContextRequest, Terminal> {
    active
        .context_management
        .validate()
        .map_err(Terminal::failed)?;
    if active
        .pending_compaction
        .as_ref()
        .is_some_and(|stage| !stage.summary_in_flight)
    {
        return Ok(PreparedContextRequest::Request(Box::new(
            next_summary_request(shared, active, turn)?,
        )));
    }
    if let Some(repeated) = nxa_context::repeated_action_run(&active.conversation) {
        shared.diagnostic(format_args!(
            "nxa-runtime: candidate low-information action repetition repeated_actions={repeated} window_calls={} reason=identical_resolved_tool_revision_arguments_and_outcome; state_change_not_observed; no_automatic_recovery",
            nxa_context::STAGNATION_WINDOW_CALLS,
        ));
    }
    let archive_available = shared.session_store.is_some()
        && shared
            .tools
            .contains_key(crate::runtime::archive::HOST_ARCHIVE_TOOL);
    let policy = active.context_management.policy;
    let archived = source_is_archived(shared, active);
    let window = active
        .context_management
        .window
        .map(|window| u64::from(window.tokens()));
    if over_byte_budget(active) {
        let Some(window) = window else {
            return Err(context_limit(active, shared.context_items_bound));
        };
        if !archived_summary_available(shared, active) {
            return Err(context_limit(active, shared.context_items_bound));
        }
        let output = active.context_management.output_reserve_tokens(window);
        let safety_headroom = active
            .context_management
            .compaction_safety_headroom_tokens(window);
        if active.continuation.is_none() {
            let pruned = prune_context_payloads(&active.conversation, archive_available)
                .map_err(Terminal::failed)?;
            if retained_bytes_for_items(active, &pruned)
                <= active.context_management.max_conversation_bytes()
                && let Ok(request) = normal_request_with_memory(
                    shared,
                    active,
                    turn,
                    &pruned,
                    active.derived_memory.as_deref(),
                )
                && let Ok(projected) = preview_old_outputs(active, request, archive_available)
            {
                let input = estimate(active, &projected);
                if !needs_compaction(
                    input,
                    window,
                    policy.trigger_percent(),
                    output,
                    safety_headroom,
                ) && input.saturating_add(output) <= window
                {
                    shared.diagnostic(format_args!(
                        "nxa-runtime: pre-compaction pruning cleared hard byte pressure estimated_input_tokens={input}; summary call skipped"
                    ));
                    return finalize_task_request(shared, active, projected, window, input, output)
                        .map(|request| PreparedContextRequest::Request(Box::new(request)));
                }
            }
        }
        let target = compaction_target(active, window, policy.target_percent());
        let recent_retention = summary_recent_retention(active, window, output);
        let input = estimate_projected_items(
            shared,
            active,
            &active.conversation,
            active.derived_memory.as_deref(),
            archive_available,
        )?;
        let memory_allowance = "x".repeat(nxa_context::MAX_MEMORY_BYTES);
        let plan = plan_summary_reduction_with_retention(
            &active.conversation,
            active.history_len,
            target,
            recent_retention,
            |items| {
                // Budget the largest accepted replacement memory, not just the old
                // summary. Otherwise an apparently fitting plan can overflow on commit.
                estimate_projected_items(
                    shared,
                    active,
                    items,
                    Some(&memory_allowance),
                    archive_available,
                )
            },
        )?;
        return match stage_planned_reduction(
            shared,
            active,
            turn,
            plan,
            input,
            target,
            window,
            output,
            archived,
            archive_available,
        )? {
            PlannedReduction::Summary(request) => Ok(PreparedContextRequest::Request(request)),
            PlannedReduction::SummaryMapPending => Ok(PreparedContextRequest::SummaryMapPending),
            PlannedReduction::TruncateCommitted | PlannedReduction::NoChange => {
                Err(context_limit(active, shared.context_items_bound))
            }
        };
    }
    let mut request = normal_request(shared, active, turn, &active.conversation)?;
    // Bound repeated old log bodies even before a large/unknown window reaches
    // its soft trigger. Keep the original request for emergency previews so
    // projection markers never replace original truncation provenance.
    let mut projected = preview_old_outputs(active, request.clone(), archive_available)?;
    let Some(window) = window else {
        active.input_estimate = estimated_input_tokens(&projected);
        return match active.context_management.max_output_tokens {
            Some(output) => projected
                .with_max_output_tokens(output)
                .map_err(Terminal::failed)
                .map(|request| PreparedContextRequest::Request(Box::new(request))),
            None => Ok(PreparedContextRequest::Request(Box::new(projected))),
        };
    };
    let input = estimate(active, &projected);
    let output = active.context_management.output_reserve_tokens(window);
    let safety_headroom = active
        .context_management
        .compaction_safety_headroom_tokens(window);
    // Only archived sources may be replaced with compact execution facts.
    // Ephemeral runs retain the existing uncertainty-pinning behavior. The
    // fixed byte ceiling is a hard guard checked above, not a soft trigger.
    if (needs_compaction(
        input,
        window,
        policy.trigger_percent(),
        output,
        safety_headroom,
    ) || input.saturating_add(output) > window)
        && active.continuation.is_none()
    {
        diagnose_budget(
            shared,
            active,
            &projected,
            "before_reduction",
            nxa_core::ModelRequestPurpose::Task,
        );
        // Deterministic pruning is cheaper than any LLM summary. Re-estimate
        // the actual pruned request; if pressure clears, dispatch it directly.
        // Truncate mode retains its explicit source-removal strategy.
        let pruned = (policy.strategy() == ContextCompactionStrategy::Summarize)
            .then(|| pruned_request_projection(shared, active, turn, archive_available))
            .transpose()?;
        let pruned_input = pruned
            .as_ref()
            .map_or(input, |candidate| estimate(active, candidate));
        if pruned.as_ref().is_some_and(|_| {
            !needs_compaction(
                pruned_input,
                window,
                policy.trigger_percent(),
                output,
                safety_headroom,
            ) && pruned_input.saturating_add(output) <= window
        }) {
            shared.diagnostic(format_args!(
                "nxa-runtime: pre-compaction pruning cleared pressure previous_estimated_input_tokens={input} estimated_input_tokens={pruned_input}; summary call skipped"
            ));
            projected = pruned.expect("cleared pruning candidate exists");
        } else {
            let target = compaction_target(active, window, policy.target_percent());
            let recent_retention = summary_recent_retention(active, window, output);
            let plan = if policy.strategy() == ContextCompactionStrategy::Summarize && archived {
                // Budget the largest accepted replacement memory, not just the old
                // summary. Otherwise an apparently fitting plan can overflow on commit.
                let memory_allowance = "x".repeat(nxa_context::MAX_MEMORY_BYTES);
                plan_summary_reduction_with_retention(
                    &active.conversation,
                    active.history_len,
                    target,
                    recent_retention,
                    |items| {
                        estimate_projected_items(
                            shared,
                            active,
                            items,
                            Some(&memory_allowance),
                            archive_available,
                        )
                    },
                )?
            } else {
                plan_reduction(&active.conversation, active.history_len, target, |items| {
                    estimate_projected_items(
                        shared,
                        active,
                        items,
                        active.derived_memory.as_deref(),
                        archive_available,
                    )
                })?
            };
            match stage_planned_reduction(
                shared,
                active,
                turn,
                plan,
                pruned_input,
                target,
                window,
                output,
                archived,
                archive_available,
            )? {
                PlannedReduction::Summary(request) => {
                    return Ok(PreparedContextRequest::Request(request));
                }
                PlannedReduction::SummaryMapPending => {
                    return Ok(PreparedContextRequest::SummaryMapPending);
                }
                PlannedReduction::TruncateCommitted => {
                    request = normal_request(shared, active, turn, &active.conversation)?;
                    projected = preview_old_outputs(active, request.clone(), archive_available)?;
                }
                PlannedReduction::NoChange => {
                    if let Some(pruned) = pruned {
                        projected = pruned;
                    }
                }
            }
        }
    }
    let mut input = estimate(active, &projected);
    if active.continuation.is_none()
        && (needs_compaction(
            input,
            window,
            policy.trigger_percent(),
            output,
            safety_headroom,
        ) || input.saturating_add(output) > window)
        // Archived summaries already selected all eligible older groups. Do
        // not immediately shorten the protected recent groups just for crossing
        // the soft trigger; emergency headroom previews remain available.
        && (!(archived && policy.strategy() == ContextCompactionStrategy::Summarize)
            || input.saturating_add(output) > window)
    {
        projected = preview_request_for_headroom(active, request, window, output)?;
        input = estimate(active, &projected);
    }
    finalize_task_request(shared, active, projected, window, input, output)
        .map(|request| PreparedContextRequest::Request(Box::new(request)))
}
