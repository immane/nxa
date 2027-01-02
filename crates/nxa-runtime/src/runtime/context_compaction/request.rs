use std::sync::Arc;

use nxa_context::{
    SUMMARY_PROMPT, TokenEstimator, conversation_with_memory, estimated_input_tokens, memory_bytes,
    project_old_tool_outputs, project_reasoning_replay, project_tool_outputs,
    project_tool_outputs_for_request, prune_context_payloads, render_context_note,
};
use nxa_core::{
    ContextCompactionStrategy, ModelContextItem, ModelInstructions, ModelRequest, ProviderEvent,
    ToolSpec, TurnId, UsageFinality,
};

use crate::runtime::model::conversation_bytes;
use crate::runtime::session::runtime_note_bytes;
use crate::runtime::{ActiveRun, Shared, Terminal};

use super::budget::diagnose_budget;
#[cfg(all(unix, feature = "session-tasks-internal"))]
use super::task_tool_excluded;
use super::{COMMAND_OUTPUT_PREVIEW_BYTES, OLD_TOOL_OUTPUT_PREVIEW_BYTES};

pub(crate) fn estimate(active: &ActiveRun, request: &ModelRequest) -> u64 {
    active.token_estimator.estimate(request)
}
#[cfg(not(all(unix, feature = "session-tasks-internal")))]
pub(crate) fn task_tool_excluded(_shared: &Shared, _active: &ActiveRun, _name: &str) -> bool {
    false
}
pub(crate) fn task_tool_spec<'a>(
    shared: &'a Shared,
    active: &ActiveRun,
    spec: &'a ToolSpec,
) -> &'a ToolSpec {
    if active.allow_helper_edits
        && let Some((helper, _)) = &shared.helper_edit_schema
        && spec.id() == helper.id()
    {
        helper
    } else {
        spec
    }
}
/// Effective task tool definitions in registration order after applying the
/// read-only plan exclusion and any run-scoped Helper schema variant.
pub(crate) fn task_tool_definitions<'a>(
    shared: &'a Shared,
    active: &'a ActiveRun,
) -> impl Iterator<Item = &'a ToolSpec> {
    shared
        .tool_definitions
        .iter()
        .filter(move |spec| !task_tool_excluded(shared, active, spec.id().name()))
        .filter(move |spec| {
            active
                .constraints
                .as_ref()
                .is_none_or(|c| c.permits(spec.id().name()))
        })
        .map(move |spec| task_tool_spec(shared, active, spec))
}
pub(crate) fn task_tool_definition_metrics(shared: &Shared, active: &ActiveRun) -> (usize, usize) {
    if active.child_follow_up {
        return (0, 0);
    }
    task_tool_definitions(shared, active).fold((0usize, 0usize), |(bytes, count), spec| {
        (
            bytes
                .saturating_add(spec.id().name().len())
                .saturating_add(spec.description().len())
                .saturating_add(spec.input_schema_json().len()),
            count + 1,
        )
    })
}
/// Estimates a projected task request directly from its components. Unlike
/// constructing `ModelRequest`, this stays available for candidates above the
/// hard request byte ceiling so reduction planning can still select exchanges
/// to summarize.
pub(crate) fn estimate_projected_items(
    shared: &Shared,
    active: &ActiveRun,
    items: &[ModelContextItem],
    memory: Option<&str>,
    archive_available: bool,
) -> Result<u64, Terminal> {
    let pruned = if active.continuation.is_some()
        || active.context_management.policy.strategy() != ContextCompactionStrategy::Summarize
    {
        items.to_vec()
    } else {
        prune_context_payloads(items, archive_available).map_err(Terminal::failed)?
    };
    let reasoning_projected = if active.continuation.is_some() {
        pruned
    } else {
        project_reasoning_replay(&pruned, active.reasoning_replay_policy)
    };
    let conversation =
        conversation_with_memory(&reasoning_projected, memory).map_err(Terminal::failed)?;
    let conversation = if active.continuation.is_some() {
        conversation
    } else {
        project_tool_outputs_for_request(
            &conversation,
            OLD_TOOL_OUTPUT_PREVIEW_BYTES,
            COMMAND_OUTPUT_PREVIEW_BYTES,
            archive_available,
        )
        .map_err(Terminal::failed)?
    };
    let instructions = active
        .run_instructions
        .as_ref()
        .unwrap_or(&shared.instructions);
    let note = task_context_note(active, &active.context_note);
    let note_bytes = runtime_note_bytes(&note, instructions.payload_bytes() > 0);
    let (tool_bytes, tool_count) = task_tool_definition_metrics(shared, active);
    let raw = nxa_context::estimated_input_tokens_for(
        instructions.payload_bytes(),
        note_bytes,
        &conversation,
        tool_bytes,
        tool_count,
    );
    Ok(active.token_estimator.estimate_from_raw(raw))
}
pub(crate) fn calibrate_estimate(active: &mut ActiveRun, events: &[ProviderEvent]) {
    observe_estimate(&mut active.token_estimator, active.input_estimate, events);
}
pub(crate) fn observe_estimate(
    estimator: &mut TokenEstimator,
    raw_estimate: u64,
    events: &[ProviderEvent],
) {
    // Usage is per invocation, not cumulative occupancy. Never lower the safety
    // margin based on one sparse response, or treat missing counters as zero.
    let actual = events.iter().rev().find_map(|event| match event {
        ProviderEvent::TurnFinished(finished) => finished.usage().input_tokens(),
        ProviderEvent::Usage(usage) if usage.finality() == UsageFinality::Final => {
            usage.input_tokens()
        }
        _ => None,
    });
    estimator.observe(raw_estimate, actual);
}
pub(crate) fn request_for(
    shared: &Shared,
    active: &ActiveRun,
    turn: &TurnId,
    items: &[ModelContextItem],
    note: String,
    memory: Option<&str>,
    summary: bool,
) -> Result<ModelRequest, Terminal> {
    let enabled = if summary || active.child_follow_up {
        Vec::new()
    } else {
        task_tool_definitions(shared, active)
            .map(|spec| spec.id().clone())
            .collect()
    };
    let request = ModelRequest::new(
        active.run.clone(),
        turn.clone(),
        active.profile.clone(),
        enabled,
        if summary {
            None
        } else {
            active.continuation.clone()
        },
        shared.effective_output_budget,
    )
    .map_err(Terminal::failed)?
    .with_session(active.session.clone())
    .with_context_management(if summary {
        active.summary_context_management()
    } else {
        active.context_management
    })
    // Summarization is a separate operation, not another coding-agent turn.
    // Inheriting task/environment directives can make it resume the task.
    .with_instructions(if summary {
        ModelInstructions::new(SUMMARY_PROMPT, "").map_err(Terminal::failed)?
    } else {
        active
            .run_instructions
            .as_ref()
            .unwrap_or(&shared.instructions)
            .clone()
    })
    .map_err(Terminal::failed)?
    .with_context_note(note)
    .map_err(Terminal::failed)?
    .with_conversation(conversation_with_memory(items, memory).map_err(Terminal::failed)?)
    .map_err(Terminal::failed)?;
    if summary || active.child_follow_up {
        Ok(request)
    } else {
        let definitions = task_tool_definitions(shared, active).cloned().collect();
        request
            .with_tool_definitions(definitions)
            .map_err(Terminal::failed)
    }
}
pub(crate) fn normal_request(
    shared: &Shared,
    active: &ActiveRun,
    turn: &TurnId,
    items: &[ModelContextItem],
) -> Result<ModelRequest, Terminal> {
    normal_request_with_memory(
        shared,
        active,
        turn,
        items,
        active.derived_memory.as_deref(),
    )
}
pub(crate) fn normal_request_with_memory(
    shared: &Shared,
    active: &ActiveRun,
    turn: &TurnId,
    items: &[ModelContextItem],
    memory: Option<&str>,
) -> Result<ModelRequest, Terminal> {
    normal_projection(shared, active, turn, items, memory, &active.context_note)
}
pub(crate) fn normal_projection(
    shared: &Shared,
    active: &ActiveRun,
    turn: &TurnId,
    items: &[ModelContextItem],
    memory: Option<&str>,
    context_note: &str,
) -> Result<ModelRequest, Terminal> {
    // The note carries only stable policy and state-change text. Per-turn
    // occupancy stays out of the request so the provider can reuse the cached
    // prefix even when the transcript grows.
    let note = task_context_note(active, context_note);
    let projected = if active.continuation.is_some() {
        items.to_vec()
    } else {
        project_reasoning_replay(items, active.reasoning_replay_policy)
    };
    request_for(shared, active, turn, &projected, note, memory, false)
}
pub(crate) fn task_context_note(active: &ActiveRun, context_note: &str) -> String {
    let mut note = context_note.to_owned();
    if active.pending_output_retry == Some(nxa_core::OutputLimitNotice::Tool) {
        note.push_str("\nThe previous response reached its output limit while proposing tools. It was discarded; no proposed tool ran. Use one small tool call with short arguments. Split long edits into focused patches; do not continue partial arguments.");
    } else if active.output_limit_recovery_used {
        note.push_str("\nAn earlier model response reached its output limit and was discarded as incomplete. Keep responses concise. Choose the next small actionable step from the accepted conversation; do not reconstruct or continue incomplete tool calls. This notice is not evidence that any action executed.");
    }
    if let Some(recovery) = active.response_recovery_note {
        note.push('\n');
        note.push_str(recovery);
    }
    render_context_note(active.context_management, &note)
}
pub(crate) fn preview_request_for_headroom(
    active: &ActiveRun,
    mut request: ModelRequest,
    window: u64,
    output: u64,
) -> Result<ModelRequest, Terminal> {
    // Project only into this request; source records and staged recent groups
    // stay exact. Summary acceptance must use the same escape hatch as tasks.
    let source = request.conversation().to_vec();
    request = request
        .with_conversation(project_old_tool_outputs(&source, 2048).map_err(Terminal::failed)?)
        .map_err(Terminal::failed)?;
    let mut input = estimate(active, &request);
    let mut preview_bytes = 2048;
    while input.saturating_add(output) > window {
        request = request
            .with_conversation(
                project_tool_outputs(&source, preview_bytes, false).map_err(Terminal::failed)?,
            )
            .map_err(Terminal::failed)?;
        input = estimate(active, &request);
        if preview_bytes == 128 {
            break;
        }
        preview_bytes /= 2;
    }
    request
        .with_context_note(task_context_note(active, &active.context_note))
        .map_err(Terminal::failed)
}
pub(crate) fn retained_request_for_items(
    shared: &Shared,
    active: &ActiveRun,
    turn: &TurnId,
    items: &[ModelContextItem],
    memory: Option<&str>,
    note: &str,
) -> Result<ModelRequest, Terminal> {
    let archive_available = shared.session_store.is_some()
        && shared
            .tools
            .contains_key(crate::runtime::archive::HOST_ARCHIVE_TOOL);
    let candidate_items = if active.continuation.is_some() {
        items.to_vec()
    } else {
        prune_context_payloads(items, archive_available).map_err(Terminal::failed)?
    };
    let original_request = normal_projection(shared, active, turn, &candidate_items, memory, note)?;
    let request = preview_old_outputs(active, original_request.clone(), archive_available)?;
    if let Some(window) = active.context_management.window {
        let window = u64::from(window.tokens());
        let output = active.context_management.output_reserve_tokens(window);
        if estimate(active, &request).saturating_add(output) > window {
            return preview_request_for_headroom(active, original_request, window, output);
        }
    }
    Ok(request)
}
pub(crate) fn preview_old_outputs(
    active: &ActiveRun,
    request: ModelRequest,
    archive_available: bool,
) -> Result<ModelRequest, Terminal> {
    if active.continuation.is_some() {
        return Ok(request);
    }
    let items = project_tool_outputs_for_request(
        request.conversation(),
        OLD_TOOL_OUTPUT_PREVIEW_BYTES,
        COMMAND_OUTPUT_PREVIEW_BYTES,
        archive_available,
    )
    .map_err(Terminal::failed)?;
    request
        .with_conversation(items)
        .and_then(|request| {
            request.with_context_note(task_context_note(active, &active.context_note))
        })
        .map_err(Terminal::failed)
}
pub(crate) fn pruned_request_projection(
    shared: &Shared,
    active: &ActiveRun,
    turn: &TurnId,
    archive_available: bool,
) -> Result<ModelRequest, Terminal> {
    let pruned = prune_context_payloads(&active.conversation, archive_available)
        .map_err(Terminal::failed)?;
    let request = normal_request_with_memory(
        shared,
        active,
        turn,
        &pruned,
        active.derived_memory.as_deref(),
    )?;
    preview_old_outputs(active, request, archive_available)
}
pub(crate) fn retained_bytes_for_items(active: &ActiveRun, items: &[ModelContextItem]) -> usize {
    let note = task_context_note(active, &active.context_note);
    conversation_bytes(items)
        .saturating_add(active.instruction_bytes)
        .saturating_add(runtime_note_bytes(&note, active.instruction_bytes > 0))
        .saturating_add(memory_bytes(active.derived_memory.as_deref()))
}
pub(crate) fn finalize_task_request(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    projected: ModelRequest,
    window: u64,
    input: u64,
    output: u64,
) -> Result<ModelRequest, Terminal> {
    if input.saturating_add(output) > window {
        diagnose_budget(
            shared,
            active,
            &projected,
            "rejected_task",
            nxa_core::ModelRequestPurpose::Task,
        );
        shared.diagnostic(format_args!(
            "nxa-runtime: context cannot fit after reduction estimated_input_tokens={input} window_tokens={window} output_reserve_tokens={output} retained_items={}; protected context was not discarded",
            projected.conversation().len(),
        ));
        return Err(Terminal::limit(
            "estimated context occupancy cannot preserve the configured output reserve",
        ));
    }
    active.input_estimate = estimated_input_tokens(&projected);
    projected
        .with_max_output_tokens(
            active
                .context_management
                .max_output_tokens
                .map_or(output, u64::from)
                .min(window - input) as u32,
        )
        .map_err(Terminal::failed)
}
