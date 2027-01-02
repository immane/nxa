use nxa_context::{memory_bytes, project_reasoning_replay, render_context_note};
use nxa_core::ModelRequest;

use crate::runtime::model::conversation_bytes;
use crate::runtime::session::runtime_note_bytes;
use crate::runtime::{ActiveRun, Shared};

use super::BudgetPayloadBytes;
use super::request::task_context_note;

pub(crate) fn diagnose_budget(
    shared: &Shared,
    active: &ActiveRun,
    request: &ModelRequest,
    stage: &'static str,
    purpose: nxa_core::ModelRequestPurpose,
) {
    // Unknown-window scripted hosts retain their existing stderr contract.
    // A host-owned sink can still collect detailed unknown-window diagnostics.
    let context_settings = if purpose == nxa_core::ModelRequestPurpose::Summary {
        active.summary_context_management()
    } else {
        active.context_management
    };
    if active.context_management.window.is_none()
        && context_settings.window.is_none()
        && !shared
            .diagnostic_writer
            .lock()
            .is_ok_and(|writer| writer.is_some())
    {
        return;
    }
    let estimator = if purpose == nxa_core::ModelRequestPurpose::Summary {
        &active.summary_token_estimator
    } else {
        &active.token_estimator
    };
    let payload = BudgetPayloadBytes::for_request(request);
    let raw = estimator.raw_estimate(request);
    let window = context_settings
        .window
        .map(|window| u64::from(window.tokens()));
    let reserve = window.map(|window| context_settings.output_reserve_tokens(window));
    let estimated = estimator.estimate(request);
    // Host-owned diagnostic sinks (TUI log files, test captures) keep the
    // disjoint byte breakdown. Ordinary server stderr gets one concise line:
    // per-turn component details otherwise bury transport failures.
    let detailed = shared
        .diagnostic_writer
        .lock()
        .is_ok_and(|writer| writer.is_some());
    if detailed {
        shared.diagnostic(format_args!(
            "nxa-runtime: context budget run={} turn={} stage={stage} purpose={purpose:?} window_tokens={window:?} configured_max_output_tokens={:?} planning_output_reserve_tokens={reserve:?} request_max_output_tokens={:?} raw_estimated_input_tokens={raw} estimated_input_tokens={estimated} estimate_scale_millis={} framing_tokens={} payload_bytes={payload:?} measurement=heuristic_not_provider_usage",
            request.run().as_str(), request.turn().as_str(), context_settings.max_output_tokens,
            request.max_output_tokens(), estimator.scale_millis(),
            ((request.conversation().len() + 2) * 32 + request.tool_definitions().len() * 64),
        ));
    } else {
        let utilization = window.map(|window| {
            let permille = estimated
                .saturating_mul(1_000)
                .checked_div(window)
                .unwrap_or(0);
            format!("{}.{}", permille / 10, permille % 10)
        });
        shared.diagnostic(format_args!(
            "nxa-runtime: context budget run={} turn={} stage={stage} purpose={purpose:?} window_tokens={window:?} estimated_input_tokens={estimated} request_max_output_tokens={:?} utilization_percent={} measurement=heuristic_not_provider_usage",
            request.run().as_str(),
            request.turn().as_str(),
            request.max_output_tokens(),
            utilization.as_deref().unwrap_or("unknown"),
        ));
    }
}
pub(crate) fn projection_overhead(active: &ActiveRun, note: &str) -> usize {
    memory_bytes(active.derived_memory.as_deref()).saturating_add(
        runtime_note_bytes(
            &render_context_note(active.context_management, note),
            active.instruction_bytes > 0,
        )
        .saturating_sub(runtime_note_bytes(note, active.instruction_bytes > 0)),
    )
}
/// Exact retained request-context bytes for the active conversation, including
/// projected memory, recovery notes, and runtime context metadata. Tool
/// definitions are outside the aggregate retained-context byte ceiling.
pub(crate) fn retained_context_bytes(active: &ActiveRun) -> usize {
    let note = task_context_note(active, &active.context_note);
    let projected = project_reasoning_replay(&active.conversation, active.reasoning_replay_policy);
    conversation_bytes(&projected)
        .saturating_add(active.instruction_bytes)
        .saturating_add(runtime_note_bytes(&note, active.instruction_bytes > 0))
        .saturating_add(memory_bytes(active.derived_memory.as_deref()))
}
pub(crate) fn over_byte_budget(active: &ActiveRun) -> bool {
    retained_context_bytes(active) > active.context_management.max_conversation_bytes()
}
