//! Lossless event, snapshot, response, and diagnostic mappings.

use std::collections::HashMap;
use std::time::Duration;

use nxa_core::provider::{ChildCompletion, ChildStatus, ImageInput};
use nxa_core::{
    AgentError, ApprovalNotice, AssistantText, CallCandidate, CallId, CommandReply,
    CommandResponse, ContextCompactionStrategy, ContextReductionMethod, CorrelationData,
    EffectState, EventPayload, Evidence, ExecutionStatus, ModelContextItem, ModelRequestPurpose,
    NormalizedArgs, OutcomeSummary, OutputLimitNotice, PersistenceState, RequestId, RunEvent,
    RunFinished, RunId, RunLifecycle, RunOutcome, SessionId, SessionMetadata, Snapshot,
    TextContent, ToolCall, ToolFinishedInfo, ToolId, ToolOutcome, ToolProgress, ToolStartedInfo,
    Usage, UsageFinality,
};
use serde_json::{Map, Value, json};

use crate::envelope::{
    DecodeError, category_name, optional_bool, optional_str, optional_u64, parse_category,
    parse_retry, parse_turn, required_bool, required_str, required_u32, required_u64,
    required_usize, retry_name,
};

/// Stable wire name for a command reply.
#[must_use]
pub fn reply_name(reply: CommandReply) -> &'static str {
    match reply {
        CommandReply::Accepted => "accepted",
        CommandReply::Rejected => "rejected",
        CommandReply::AlreadyFinalized => "finalized",
        CommandReply::StaleOrUnknownTarget => "stale",
        CommandReply::Busy => "busy",
    }
}

/// Parses a command reply, accepting the revision-1 names and the HTTP aliases.
pub fn parse_reply(name: &str) -> Result<CommandReply, DecodeError> {
    match name {
        "accepted" => Ok(CommandReply::Accepted),
        "rejected" => Ok(CommandReply::Rejected),
        "finalized" => Ok(CommandReply::AlreadyFinalized),
        "stale" => Ok(CommandReply::StaleOrUnknownTarget),
        "busy" => Ok(CommandReply::Busy),
        other => Err(DecodeError::UnknownReply(other.to_owned())),
    }
}

/// Encodes a complete run-event frame.
#[must_use]
pub fn encode_run_event(event: &RunEvent) -> Value {
    let mut map = Map::new();
    map.insert("v".to_owned(), json!(1));
    map.insert("kind".to_owned(), json!("event"));
    map.insert("session".to_owned(), json!(event.session().as_str()));
    map.insert("run".to_owned(), json!(event.run().as_str()));
    map.insert("seq".to_owned(), json!(event.seq()));
    map.insert("payload".to_owned(), encode_payload(event.payload()));
    Value::Object(map)
}

/// Decodes a complete run-event frame.
pub fn decode_run_event(map: &Map<String, Value>) -> Result<RunEvent, DecodeError> {
    let session = SessionId::new(required_str(map, "session")?)
        .map_err(|_| DecodeError::InvalidField("session"))?;
    let run =
        RunId::new(required_str(map, "run")?).map_err(|_| DecodeError::InvalidField("run"))?;
    let seq = required_u64(map, "seq")?;
    let payload = map
        .get("payload")
        .ok_or(DecodeError::MissingField("payload"))?;
    Ok(RunEvent::new(session, run, seq, decode_payload(payload)?))
}

fn encode_payload(payload: &EventPayload) -> Value {
    match payload {
        EventPayload::RunStarted { request } => {
            json!({ "type": "run-started", "request": request.as_str() })
        }
        EventPayload::UserSteered { request, text } => {
            json!({ "type": "user-steered", "id": request.as_str(), "text": text })
        }
        EventPayload::ChildDelivered(result) => {
            let mut value = encode_child_completion(result);
            value["type"] = json!("child-completion");
            value
        }
        EventPayload::AssistantTextDelta(fragment) => json!({
            "type": "assistant-text",
            "turn": fragment.turn.as_str(),
            "item": fragment.item_key,
            "text": fragment.text,
        }),
        EventPayload::AssistantReasoningDelta(fragment) => json!({
            "type": "assistant-reasoning",
            "turn": fragment.turn.as_str(),
            "item": fragment.item_key,
            "text": fragment.text,
        }),
        EventPayload::ContextReduced {
            method,
            removed_items,
            retained_items,
            item_limit,
            retained_bytes,
            byte_limit,
        } => json!({
            "type": "context-reduced",
            "method": method.as_str(),
            "removed_items": removed_items,
            "retained_items": retained_items,
            "item_limit": item_limit,
            "retained_bytes": retained_bytes,
            "byte_limit": byte_limit,
        }),
        EventPayload::ModelRequestStarted {
            turn,
            purpose,
            estimated_input_tokens,
            raw_estimated_input_tokens,
            estimate_scale_millis,
            context_window_tokens,
            context_trigger_percent,
            context_target_percent,
            compaction_strategy,
            max_output_tokens,
            projected_tool_outputs,
        } => json!({
            "type": "model-request-started",
            "turn": turn.as_str(),
            "purpose": purpose_name(*purpose),
            "estimated_input_tokens": estimated_input_tokens,
            "raw_estimated_input_tokens": raw_estimated_input_tokens,
            "estimate_scale_millis": estimate_scale_millis,
            "context_window_tokens": context_window_tokens,
            "context_trigger_percent": context_trigger_percent,
            "context_target_percent": context_target_percent,
            "compaction_strategy": compaction_name(*compaction_strategy),
            "max_output_tokens": max_output_tokens,
            "projected_tool_outputs": projected_tool_outputs,
        }),
        EventPayload::ModelRequestFinished {
            turn,
            response_validated,
        } => json!({
            "type": "model-request-finished",
            "turn": turn.as_str(),
            "response_validated": response_validated,
        }),
        EventPayload::ModelResponseDiscarded {
            turn,
            output_limit,
            retry,
        } => {
            let mut value = json!({ "type": "model-response-discarded", "turn": turn.as_str() });
            if let Some(output_limit) = output_limit {
                value["output_limit"] = json!(output_limit.as_str());
                value["retry"] = json!(*retry);
            } else if *retry {
                value["retry"] = json!(true);
            }
            value
        }
        EventPayload::ModelRequestRetrying {
            turn,
            attempt,
            max_attempts,
            delay_seconds,
            category,
        } => json!({
            "type": "model-request-retrying",
            "turn": turn.as_str(),
            "attempt": attempt,
            "max_attempts": max_attempts,
            "delay_seconds": delay_seconds,
            "category": category_name(*category),
        }),
        EventPayload::ToolCallPreview { item_key } => {
            json!({ "type": "tool-call-preview", "item": item_key })
        }
        EventPayload::ApprovalRequired(notice) => {
            let mut value = json!({
                "type": "approval-required",
                "approval": notice.approval.as_str(),
                "call": notice.call.as_str(),
                "summary": notice.summary,
                "scope": notice.scope_summary,
                "args_preview": notice.args_preview,
                "session_directory": notice.session_directory,
                "run_tool": notice.run_tool,
                "expires_at_elapsed": {
                    "secs": notice.expires_at_elapsed.as_secs(),
                    "nanos": notice.expires_at_elapsed.subsec_nanos(),
                },
            });
            value["type"] = json!("approval-required");
            value
        }
        EventPayload::ToolStarted(info) => json!({
            "type": "tool-started",
            "call": info.call.as_str(),
            "tool": info.tool.name(),
            "revision": info.tool.revision(),
            "args_preview": info.args_preview,
        }),
        EventPayload::ToolOutput(progress) => json!({
            "type": "tool-output",
            "call": progress.call.as_str(),
            "preview": progress.preview,
            "truncated": progress.truncated,
        }),
        EventPayload::ToolFinished(info) => json!({
            "type": "tool-finished",
            "call": info.call.as_str(),
            "outcome": encode_tool_outcome(&info.outcome),
        }),
        EventPayload::UsageUpdated(usage) => {
            let mut value = encode_usage(usage);
            value["type"] = json!("usage");
            value
        }
        EventPayload::RunFinished(finished) => {
            let mut value = json!({
                "type": "run-finished",
                "outcome": outcome_name(finished.outcome()),
                "persistence": persistence_name(finished.persistence()),
                "error": finished.error().map(encode_agent_error_value),
                "persistence_error": finished.persistence_error().map(encode_agent_error_value),
            });
            if finished.session_size_warning {
                value["session_size_warning"] = json!(true)
            }
            value
        }
    }
}

fn decode_payload(value: &Value) -> Result<EventPayload, DecodeError> {
    let map = object(value, "payload")?;
    let kind = required_str(map, "type")?;
    match kind {
        "run-started" => Ok(EventPayload::RunStarted {
            request: parse_request_id(map, "request")?,
        }),
        "user-steered" => Ok(EventPayload::UserSteered {
            request: parse_request_id(map, "id")?,
            text: required_str(map, "text")?.to_owned(),
        }),
        "child-completion" => Ok(EventPayload::ChildDelivered(decode_child_completion(map)?)),
        "assistant-text" => Ok(EventPayload::AssistantTextDelta(decode_assistant_text(
            map,
        )?)),
        "assistant-reasoning" => Ok(EventPayload::AssistantReasoningDelta(
            decode_assistant_text(map)?,
        )),
        "context-reduced" => Ok(EventPayload::ContextReduced {
            method: parse_reduction_method(required_str(map, "method")?)?,
            removed_items: required_usize(map, "removed_items")?,
            retained_items: required_usize(map, "retained_items")?,
            item_limit: required_usize(map, "item_limit")?,
            retained_bytes: required_usize(map, "retained_bytes")?,
            byte_limit: required_usize(map, "byte_limit")?,
        }),
        "model-request-started" => Ok(EventPayload::ModelRequestStarted {
            turn: parse_turn(map, "turn")?,
            purpose: parse_purpose(required_str(map, "purpose")?)?,
            estimated_input_tokens: optional_u64(map, "estimated_input_tokens")?,
            raw_estimated_input_tokens: optional_u64(map, "raw_estimated_input_tokens")?,
            estimate_scale_millis: required_u64(map, "estimate_scale_millis")?,
            context_window_tokens: optional_u32(map, "context_window_tokens")?,
            context_trigger_percent: required_u8(map, "context_trigger_percent")?,
            context_target_percent: required_u8(map, "context_target_percent")?,
            compaction_strategy: parse_compaction(required_str(map, "compaction_strategy")?)?,
            max_output_tokens: optional_u32(map, "max_output_tokens")?,
            projected_tool_outputs: required_usize(map, "projected_tool_outputs")?,
        }),
        "model-request-finished" => Ok(EventPayload::ModelRequestFinished {
            turn: parse_turn(map, "turn")?,
            response_validated: required_bool(map, "response_validated")?,
        }),
        "model-response-discarded" => Ok(EventPayload::ModelResponseDiscarded {
            turn: parse_turn(map, "turn")?,
            output_limit: match optional_str(map, "output_limit")? {
                Some(name) => Some(parse_output_limit(name)?),
                None => None,
            },
            retry: optional_bool(map, "retry")?.unwrap_or(false),
        }),
        "model-request-retrying" => Ok(EventPayload::ModelRequestRetrying {
            turn: parse_turn(map, "turn")?,
            attempt: required_u32(map, "attempt")?,
            max_attempts: required_u32(map, "max_attempts")?,
            delay_seconds: required_u64(map, "delay_seconds")?,
            category: parse_category(required_str(map, "category")?)?,
        }),
        "tool-call-preview" => Ok(EventPayload::ToolCallPreview {
            item_key: required_str(map, "item")?.to_owned(),
        }),
        "approval-required" => Ok(EventPayload::ApprovalRequired(decode_notice(map)?)),
        "tool-started" => {
            let info = ToolStartedInfo {
                call: parse_call_id(map, "call")?,
                tool: parse_tool_id(map)?,
                args_preview: optional_str(map, "args_preview")?.map(str::to_owned),
            };
            info.validate()
                .map_err(|_| DecodeError::InvalidField("args_preview"))?;
            Ok(EventPayload::ToolStarted(info))
        }
        "tool-output" => Ok(EventPayload::ToolOutput(
            ToolProgress::new(
                parse_call_id(map, "call")?,
                required_str(map, "preview")?,
                required_bool(map, "truncated")?,
            )
            .map_err(|_| DecodeError::InvalidField("preview"))?,
        )),
        "tool-finished" => Ok(EventPayload::ToolFinished(ToolFinishedInfo {
            call: parse_call_id(map, "call")?,
            outcome: decode_tool_outcome(
                map.get("outcome")
                    .ok_or(DecodeError::MissingField("outcome"))?,
            )?,
        })),
        "usage" => Ok(EventPayload::UsageUpdated(decode_usage(value)?)),
        "run-finished" => Ok(EventPayload::RunFinished(decode_run_finished(map)?)),
        other => Err(DecodeError::UnknownPayload(other.to_owned())),
    }
}

fn encode_child_completion(result: &ChildCompletion) -> Value {
    let mut value = json!({
        "parent_run": result.parent().as_str(),
        "job_id": result.job().as_str(),
        "status": result.status().as_str(),
        "text": result.text(),
        "truncated": result.truncated(),
        "follow_up": result.is_follow_up(),
    });
    if let Some(usage) = result.usage() {
        value["usage"] = encode_usage(&usage);
    }
    value
}

fn decode_child_completion(map: &Map<String, Value>) -> Result<ChildCompletion, DecodeError> {
    let status = ChildStatus::parse(required_str(map, "status")?)
        .map_err(|_| DecodeError::InvalidField("status"))?;
    let mut result = ChildCompletion::new(
        parse_run_id(map, "parent_run")?,
        parse_request_id(map, "job_id")?,
        status,
        required_str(map, "text")?.to_owned(),
        required_bool(map, "truncated")?,
    )
    .map_err(|_| DecodeError::InvalidField("child-completion"))?;
    if optional_bool(map, "follow_up")?.unwrap_or(false) {
        result = result.into_follow_up();
    }
    if let Some(usage) = map.get("usage") {
        result = result.with_usage(decode_usage(usage)?);
    }
    Ok(result)
}

fn decode_assistant_text(map: &Map<String, Value>) -> Result<AssistantText, DecodeError> {
    AssistantText::new(
        parse_turn(map, "turn")?,
        required_str(map, "item")?,
        required_str(map, "text")?,
    )
    .map_err(|_| DecodeError::InvalidField("assistant-text"))
}

fn decode_notice(map: &Map<String, Value>) -> Result<ApprovalNotice, DecodeError> {
    let mut notice = ApprovalNotice::new(
        parse_approval_id(map, "approval")?,
        parse_call_id(map, "call")?,
        required_str(map, "summary")?,
        required_str(map, "scope")?,
        decode_duration(
            map.get("expires_at_elapsed")
                .ok_or(DecodeError::MissingField("expires_at_elapsed"))?,
        )?,
    )
    .map_err(|_| DecodeError::InvalidField("approval"))?;
    notice.args_preview = optional_str(map, "args_preview")?.map(str::to_owned);
    notice.session_directory = optional_str(map, "session_directory")?.map(str::to_owned);
    notice.run_tool = optional_bool(map, "run_tool")?.unwrap_or(false);
    notice
        .validate()
        .map_err(|_| DecodeError::InvalidField("approval"))?;
    Ok(notice)
}

fn encode_tool_outcome(outcome: &ToolOutcome) -> Value {
    json!({
        "status": status_name(outcome.status()),
        "effect": effect_name(outcome.effect()),
        "evidence": evidence_name(outcome.evidence()),
        "content": outcome.content(),
        "truncated": outcome.is_truncated(),
    })
}

fn decode_tool_outcome(value: &Value) -> Result<ToolOutcome, DecodeError> {
    let map = object(value, "outcome")?;
    ToolOutcome::new(
        parse_status(required_str(map, "status")?)?,
        parse_effect(required_str(map, "effect")?)?,
        parse_evidence(required_str(map, "evidence")?)?,
        required_str(map, "content")?,
        required_bool(map, "truncated")?,
    )
    .map_err(|_| DecodeError::InvalidField("outcome"))
}

fn encode_usage(usage: &Usage) -> Value {
    json!({
        "input": usage.input_tokens(),
        "output": usage.output_tokens(),
        "cache_read": usage.cache_read_input_tokens(),
        "cache_write": usage.cache_write_input_tokens(),
        "finality": finality_name(usage.finality()),
    })
}

fn decode_usage(value: &Value) -> Result<Usage, DecodeError> {
    let map = object(value, "usage")?;
    Ok(Usage::new(
        optional_u64(map, "input")?,
        optional_u64(map, "output")?,
        parse_finality(required_str(map, "finality")?)?,
    )
    .with_cache(
        optional_u64(map, "cache_read")?,
        optional_u64(map, "cache_write")?,
    ))
}

fn decode_run_finished(map: &Map<String, Value>) -> Result<RunFinished, DecodeError> {
    let outcome = parse_outcome(required_str(map, "outcome")?)?;
    let persistence = parse_persistence(required_str(map, "persistence")?)?;
    let persistence_error = match map.get("persistence_error") {
        None | Some(Value::Null) => None,
        Some(value) => Some(decode_agent_error(value)?),
    };
    let mut finished = RunFinished::new(outcome, persistence, persistence_error)
        .map_err(|_| DecodeError::InvalidField("persistence"))?;
    if let Some(value) = map.get("session_size_warning") {
        finished.session_size_warning = value
            .as_bool()
            .ok_or(DecodeError::InvalidField("session_size_warning"))?;
    }
    if let Some(value) = map.get("error")
        && !value.is_null()
    {
        finished = finished.with_error(decode_agent_error(value)?);
    }
    Ok(finished)
}

fn decode_duration(value: &Value) -> Result<Duration, DecodeError> {
    let map = object(value, "expires_at_elapsed")?;
    let seconds = required_u64(map, "secs")?;
    let nanos = required_u64(map, "nanos")?;
    let nanos = u32::try_from(nanos).map_err(|_| DecodeError::InvalidField("nanos"))?;
    if nanos >= 1_000_000_000 {
        return Err(DecodeError::InvalidField("nanos"));
    }
    Ok(Duration::new(seconds, nanos))
}

/// Encodes a bounded snapshot.
#[must_use]
pub fn encode_snapshot(snapshot: &Snapshot) -> Value {
    let (lifecycle, outcome) = match snapshot.lifecycle() {
        RunLifecycle::Active => ("active", Value::Null),
        RunLifecycle::Finalized(outcome) => {
            ("finalized", Value::String(outcome_name(outcome).to_owned()))
        }
    };
    json!({
        "session": snapshot.session().as_str(),
        "run": snapshot.run().as_str(),
        "lifecycle": lifecycle,
        "outcome": outcome,
        "last_sequence": snapshot.last_sequence(),
        "pending_approvals": snapshot
            .pending_approvals()
            .iter()
            .map(|approval| approval.as_str())
            .collect::<Vec<_>>(),
        "known_outcomes": snapshot
            .known_outcomes()
            .iter()
            .map(encode_outcome_summary)
            .collect::<Vec<_>>(),
        "content_truncated": snapshot.is_content_truncated(),
    })
}

/// Decodes a bounded snapshot.
pub fn decode_snapshot(value: &Value) -> Result<Snapshot, DecodeError> {
    let map = object(value, "snapshot")?;
    let lifecycle = match required_str(map, "lifecycle")? {
        "active" => RunLifecycle::Active,
        "finalized" => RunLifecycle::Finalized(parse_outcome(required_str(map, "outcome")?)?),
        _ => return Err(DecodeError::InvalidField("lifecycle")),
    };
    let pending_approvals = required_array(map, "pending_approvals")?
        .iter()
        .map(|value| {
            value
                .as_str()
                .ok_or(DecodeError::InvalidField("pending_approvals"))
                .and_then(|raw| {
                    nxa_core::ApprovalId::new(raw)
                        .map_err(|_| DecodeError::InvalidField("pending_approvals"))
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let known_outcomes = required_array(map, "known_outcomes")?
        .iter()
        .map(decode_outcome_summary)
        .collect::<Result<Vec<_>, _>>()?;
    Snapshot::new(
        parse_session_id(map, "session")?,
        parse_run_id(map, "run")?,
        optional_u64(map, "last_sequence")?,
        lifecycle,
        pending_approvals,
        known_outcomes,
        required_bool(map, "content_truncated")?,
    )
    .map_err(|_| DecodeError::InvalidField("snapshot"))
}

fn encode_outcome_summary(summary: &OutcomeSummary) -> Value {
    json!({
        "call": summary.call.as_str(),
        "status": status_name(summary.status),
        "effect": effect_name(summary.effect),
        "evidence": evidence_name(summary.evidence),
    })
}

fn decode_outcome_summary(value: &Value) -> Result<OutcomeSummary, DecodeError> {
    let map = object(value, "known_outcomes")?;
    Ok(OutcomeSummary {
        call: parse_call_id(map, "call")?,
        status: parse_status(required_str(map, "status")?)?,
        effect: parse_effect(required_str(map, "effect")?)?,
        evidence: parse_evidence(required_str(map, "evidence")?)?,
    })
}

/// Encodes a correlated command response losslessly.
#[must_use]
pub fn encode_command_response(response: &CommandResponse) -> Value {
    let mut map = Map::new();
    map.insert("request".to_owned(), json!(response.request().as_str()));
    map.insert("reply".to_owned(), json!(reply_name(response.reply())));
    if let Some(error) = response.error() {
        map.insert("error".to_owned(), encode_agent_error(error));
    }
    if let Some(run) = response.run() {
        map.insert("run".to_owned(), json!(run.as_str()));
    }
    if response.has_sessions() {
        if response.shared_history_unavailable() {
            map.insert("shared_unavailable".to_owned(), Value::Bool(true));
        }
        let titles = response.session_titles();
        map.insert(
            "sessions".to_owned(),
            Value::Array(
                response
                    .sessions()
                    .iter()
                    .map(|session| {
                        let mut value = json!({
                            "session": session.session.as_str(),
                            "logical_revision": session.logical_revision,
                        });
                        if let Some(title) = titles.get(&session.session) {
                            value["title"] = json!(title);
                        }
                        value
                    })
                    .collect(),
            ),
        );
    }
    if let Some(session) = response.restored_session() {
        map.insert("restored_session".to_owned(), json!(session.as_str()));
    }
    if !response.restored_history().is_empty() || response.restored_omitted_items() > 0 {
        map.insert(
            "restored_history".to_owned(),
            Value::Array(
                response
                    .restored_history()
                    .iter()
                    .map(encode_context_item)
                    .collect(),
            ),
        );
        map.insert(
            "restored_omitted_items".to_owned(),
            json!(response.restored_omitted_items()),
        );
    }
    Value::Object(map)
}

/// Decodes a correlated command response losslessly.
pub fn decode_command_response(value: &Value) -> Result<CommandResponse, DecodeError> {
    let map = object(value, "command-response")?;
    let mut response = CommandResponse::new(
        parse_request_id(map, "request")?,
        parse_reply(required_str(map, "reply")?)?,
        match map.get("run") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or(DecodeError::InvalidField("run"))
                    .and_then(|raw| {
                        RunId::new(raw).map_err(|_| DecodeError::InvalidField("run"))
                    })?,
            ),
        },
    );
    if let Some(error) = map.get("error")
        && !error.is_null()
    {
        response = response.with_error(decode_agent_error(error)?);
    }
    if let Some(value) = map.get("sessions") {
        let mut sessions = Vec::new();
        let mut titles = HashMap::new();
        for entry in value
            .as_array()
            .ok_or(DecodeError::InvalidField("sessions"))?
        {
            let metadata = decode_session_metadata(entry)?;
            if let Some(title) = entry
                .get("title")
                .and_then(Value::as_str)
                .filter(|title| !title.is_empty())
            {
                titles.insert(metadata.session.clone(), title.to_owned());
            }
            sessions.push(metadata);
        }
        let shared_unavailable = match map.get("shared_unavailable") {
            Some(Value::Bool(value)) => *value,
            None => false,
            _ => return Err(DecodeError::InvalidField("shared_unavailable")),
        };
        response = response
            .with_session_listing(nxa_core::store::SessionListing {
                sessions,
                shared_unavailable,
            })
            .with_session_titles(titles);
    }
    if let Some(value) = map.get("restored_session")
        && !value.is_null()
    {
        response = response.with_restored_session(
            SessionId::new(
                value
                    .as_str()
                    .ok_or(DecodeError::InvalidField("restored_session"))?,
            )
            .map_err(|_| DecodeError::InvalidField("restored_session"))?,
        );
    }
    if map.contains_key("restored_history") || map.contains_key("restored_omitted_items") {
        let items = match map.get("restored_history") {
            None | Some(Value::Null) => Vec::new(),
            Some(value) => value
                .as_array()
                .ok_or(DecodeError::InvalidField("restored_history"))?
                .iter()
                .map(decode_context_item)
                .collect::<Result<Vec<_>, _>>()?,
        };
        let omitted = optional_u64(map, "restored_omitted_items")?.unwrap_or(0);
        let omitted = usize::try_from(omitted)
            .map_err(|_| DecodeError::InvalidField("restored_omitted_items"))?;
        response = response.with_restored_history(items, omitted);
    }
    Ok(response)
}

fn decode_session_metadata(value: &Value) -> Result<SessionMetadata, DecodeError> {
    let map = object(value, "sessions")?;
    Ok(SessionMetadata {
        session: parse_session_id(map, "session")?,
        logical_revision: required_u64(map, "logical_revision")?,
    })
}

/// Encodes the safe fields of an agent error, including bounded correlation.
#[must_use]
pub fn encode_agent_error(error: &AgentError) -> Value {
    encode_agent_error_value(error)
}

fn encode_agent_error_value(error: &AgentError) -> Value {
    let mut value = json!({
        "category": category_name(error.category()),
        "message": error.message(),
        "retry": retry_name(error.retry()),
    });
    let correlation = error
        .correlation()
        .iter()
        .map(|(key, value)| json!({ "key": key, "value": value }))
        .collect::<Vec<_>>();
    if !correlation.is_empty() {
        value["correlation"] = Value::Array(correlation);
    }
    value
}

/// Decodes an agent error from its safe wire fields.
pub fn decode_agent_error(value: &Value) -> Result<AgentError, DecodeError> {
    let map = object(value, "error")?;
    let mut correlation = CorrelationData::new();
    if let Some(entries) = map.get("correlation") {
        let entries = entries
            .as_array()
            .ok_or(DecodeError::InvalidField("correlation"))?;
        for entry in entries {
            let entry = object(entry, "correlation")?;
            correlation
                .push(required_str(entry, "key")?, required_str(entry, "value")?)
                .map_err(|_| DecodeError::InvalidField("correlation"))?;
        }
    }
    AgentError::with_correlation(
        parse_category(required_str(map, "category")?)?,
        required_str(map, "message")?,
        correlation,
        parse_retry(required_str(map, "retry")?)?,
    )
    .map_err(|_| DecodeError::InvalidField("error"))
}

fn encode_context_item(item: &ModelContextItem) -> Value {
    match item {
        ModelContextItem::UserText(text) => {
            json!({ "type": "user-text", "text": text.as_str() })
        }
        ModelContextItem::UserImage { text, images } => json!({
            "type": "user-image",
            "text": text.as_ref().map(TextContent::as_str),
            "images": images
                .iter()
                .map(|image| json!({ "mime": image.mime(), "base64": image.base64() }))
                .collect::<Vec<_>>(),
        }),
        ModelContextItem::ChildCompletion(result) => {
            let mut value = encode_child_completion(result);
            value["type"] = json!("child-completion");
            value
        }
        ModelContextItem::AssistantText {
            item_key,
            text,
            reasoning,
        } => json!({
            "type": "assistant-text",
            "item": item_key.as_str(),
            "text": text.as_str(),
            "reasoning": reasoning,
        }),
        ModelContextItem::AssistantCall {
            item_key,
            provider_ref,
            call,
            reasoning,
        } => json!({
            "type": "assistant-call",
            "item": item_key.as_str(),
            "provider_ref": provider_ref.as_str(),
            "call": encode_tool_call(call),
            "reasoning": reasoning,
        }),
        ModelContextItem::AssistantDeniedCall {
            call,
            candidate,
            reasoning,
        } => json!({
            "type": "assistant-denied-call",
            "call": call.as_str(),
            "candidate": {
                "item": candidate.item_key(),
                "provider_ref": candidate.provider_ref(),
                "tool": candidate.tool_name(),
                "args": candidate.arguments_json(),
            },
            "reasoning": reasoning,
        }),
        ModelContextItem::AssistantReasoning { reasoning } => {
            json!({ "type": "assistant-reasoning", "reasoning": reasoning })
        }
        ModelContextItem::ToolResult {
            call,
            item_key,
            provider_ref,
            tool,
            outcome,
        } => json!({
            "type": "tool-result",
            "call": call.as_str(),
            "item": item_key.as_str(),
            "provider_ref": provider_ref.as_str(),
            "tool": encode_tool_id(tool),
            "outcome": encode_tool_outcome(outcome),
        }),
    }
}

fn decode_context_item(value: &Value) -> Result<ModelContextItem, DecodeError> {
    let map = object(value, "context-item")?;
    match required_str(map, "type")? {
        "user-text" => ModelContextItem::user_text(required_str(map, "text")?)
            .map_err(|_| DecodeError::InvalidField("text")),
        "user-image" => {
            let images = required_array(map, "images")?
                .iter()
                .map(decode_image)
                .collect::<Result<Vec<_>, _>>()?;
            let text = optional_str(map, "text")?.unwrap_or_default().to_owned();
            ModelContextItem::user_images(text, images)
                .map_err(|_| DecodeError::InvalidField("images"))
        }
        "child-completion" => Ok(ModelContextItem::ChildCompletion(decode_child_completion(
            map,
        )?)),
        "assistant-text" => ModelContextItem::assistant_text_with_reasoning(
            required_str(map, "item")?,
            required_str(map, "text")?,
            optional_str(map, "reasoning")?.map(str::to_owned),
        )
        .map_err(|_| DecodeError::InvalidField("assistant-text")),
        "assistant-call" => {
            let call = decode_tool_call(map.get("call").ok_or(DecodeError::MissingField("call"))?)?;
            ModelContextItem::assistant_call_with_reasoning(
                required_str(map, "item")?,
                required_str(map, "provider_ref")?,
                call,
                optional_str(map, "reasoning")?.map(str::to_owned),
            )
            .map_err(|_| DecodeError::InvalidField("assistant-call"))
        }
        "assistant-denied-call" => {
            let candidate = object(
                map.get("candidate")
                    .ok_or(DecodeError::MissingField("candidate"))?,
                "candidate",
            )?;
            let candidate = CallCandidate::new(
                required_str(candidate, "item")?,
                required_str(candidate, "provider_ref")?,
                required_str(candidate, "tool")?,
                required_str(candidate, "args")?,
            )
            .map_err(|_| DecodeError::InvalidField("candidate"))?;
            ModelContextItem::assistant_denied_call(
                parse_call_id(map, "call")?,
                candidate,
                optional_str(map, "reasoning")?.map(str::to_owned),
            )
            .map_err(|_| DecodeError::InvalidField("assistant-denied-call"))
        }
        "assistant-reasoning" => {
            ModelContextItem::assistant_reasoning(required_str(map, "reasoning")?.to_owned())
                .map_err(|_| DecodeError::InvalidField("reasoning"))
        }
        "tool-result" => {
            let tool = map
                .get("tool")
                .ok_or(DecodeError::MissingField("tool"))
                .and_then(decode_tool_id)?;
            let outcome = decode_tool_outcome(
                map.get("outcome")
                    .ok_or(DecodeError::MissingField("outcome"))?,
            )?;
            ModelContextItem::tool_result(
                parse_call_id(map, "call")?,
                required_str(map, "item")?,
                required_str(map, "provider_ref")?,
                tool,
                outcome,
            )
            .map_err(|_| DecodeError::InvalidField("tool-result"))
        }
        other => Err(DecodeError::UnknownPayload(other.to_owned())),
    }
}

fn encode_tool_id(tool: &ToolId) -> Value {
    json!({ "name": tool.name(), "revision": tool.revision() })
}

fn decode_tool_id(value: &Value) -> Result<ToolId, DecodeError> {
    let map = object(value, "tool")?;
    let revision = required_u64(map, "revision")?;
    let revision = u32::try_from(revision).map_err(|_| DecodeError::InvalidField("revision"))?;
    ToolId::new(required_str(map, "name")?, revision).map_err(|_| DecodeError::InvalidField("tool"))
}

fn parse_tool_id(map: &Map<String, Value>) -> Result<ToolId, DecodeError> {
    let revision = required_u64(map, "revision")?;
    let revision = u32::try_from(revision).map_err(|_| DecodeError::InvalidField("revision"))?;
    ToolId::new(required_str(map, "tool")?, revision).map_err(|_| DecodeError::InvalidField("tool"))
}

fn encode_tool_call(call: &ToolCall) -> Value {
    json!({
        "run": call.run().as_str(),
        "turn": call.turn().as_str(),
        "call": call.call().as_str(),
        "tool": encode_tool_id(call.tool()),
        "args": call.args().as_str(),
    })
}

fn decode_tool_call(value: &Value) -> Result<ToolCall, DecodeError> {
    let map = object(value, "call")?;
    Ok(ToolCall::new(
        parse_run_id(map, "run")?,
        parse_turn(map, "turn")?,
        parse_call_id(map, "call")?,
        map.get("tool")
            .ok_or(DecodeError::MissingField("tool"))
            .and_then(decode_tool_id)?,
        NormalizedArgs::new(required_str(map, "args")?)
            .map_err(|_| DecodeError::InvalidField("args"))?,
    ))
}

fn decode_image(value: &Value) -> Result<ImageInput, DecodeError> {
    let map = object(value, "image")?;
    ImageInput::new(required_str(map, "mime")?, required_str(map, "base64")?)
        .map_err(|_| DecodeError::InvalidField("images"))
}

fn object<'a>(
    value: &'a Value,
    field: &'static str,
) -> Result<&'a Map<String, Value>, DecodeError> {
    value.as_object().ok_or(DecodeError::InvalidField(field))
}

fn required_array<'a>(
    map: &'a Map<String, Value>,
    field: &'static str,
) -> Result<&'a Vec<Value>, DecodeError> {
    map.get(field)
        .and_then(Value::as_array)
        .ok_or(DecodeError::MissingField(field))
}

fn required_u8(map: &Map<String, Value>, field: &'static str) -> Result<u8, DecodeError> {
    let value = required_u64(map, field)?;
    u8::try_from(value).map_err(|_| DecodeError::InvalidField(field))
}

fn optional_u32(map: &Map<String, Value>, field: &'static str) -> Result<Option<u32>, DecodeError> {
    optional_u64(map, field)?
        .map(|value| u32::try_from(value).map_err(|_| DecodeError::InvalidField(field)))
        .transpose()
}

fn parse_session_id(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<SessionId, DecodeError> {
    SessionId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_run_id(map: &Map<String, Value>, field: &'static str) -> Result<RunId, DecodeError> {
    RunId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_request_id(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<RequestId, DecodeError> {
    RequestId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_call_id(map: &Map<String, Value>, field: &'static str) -> Result<CallId, DecodeError> {
    CallId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_approval_id(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<nxa_core::ApprovalId, DecodeError> {
    nxa_core::ApprovalId::new(required_str(map, field)?)
        .map_err(|_| DecodeError::InvalidField(field))
}

fn purpose_name(purpose: ModelRequestPurpose) -> &'static str {
    match purpose {
        ModelRequestPurpose::Task => "task",
        ModelRequestPurpose::Summary => "summary",
    }
}

fn parse_purpose(name: &str) -> Result<ModelRequestPurpose, DecodeError> {
    match name {
        "task" => Ok(ModelRequestPurpose::Task),
        "summary" => Ok(ModelRequestPurpose::Summary),
        _ => Err(DecodeError::InvalidField("purpose")),
    }
}

fn parse_output_limit(name: &str) -> Result<OutputLimitNotice, DecodeError> {
    match name {
        "reasoning" => Ok(OutputLimitNotice::Reasoning),
        "text" => Ok(OutputLimitNotice::Text),
        "tool" => Ok(OutputLimitNotice::Tool),
        "oversized_edit" => Ok(OutputLimitNotice::OversizedEdit),
        "empty" => Ok(OutputLimitNotice::Empty),
        _ => Err(DecodeError::InvalidField("output_limit")),
    }
}

fn compaction_name(strategy: ContextCompactionStrategy) -> &'static str {
    match strategy {
        ContextCompactionStrategy::Summarize => "summarize",
        ContextCompactionStrategy::Truncate => "truncate",
    }
}

fn parse_compaction(name: &str) -> Result<ContextCompactionStrategy, DecodeError> {
    match name {
        "summarize" => Ok(ContextCompactionStrategy::Summarize),
        "truncate" => Ok(ContextCompactionStrategy::Truncate),
        _ => Err(DecodeError::InvalidField("compaction_strategy")),
    }
}

fn parse_reduction_method(name: &str) -> Result<ContextReductionMethod, DecodeError> {
    match name {
        "bounded-history" => Ok(ContextReductionMethod::BoundedHistory),
        "combined" => Ok(ContextReductionMethod::Combined),
        "initial-history-omission" => Ok(ContextReductionMethod::InitialHistoryOmission),
        "summarize" => Ok(ContextReductionMethod::Summarize),
        "truncate" => Ok(ContextReductionMethod::Truncate),
        "summary-failed" => Ok(ContextReductionMethod::SummaryFailed),
        _ => Err(DecodeError::InvalidField("method")),
    }
}

fn outcome_name(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Completed => "completed",
        RunOutcome::Failed => "failed",
        RunOutcome::Refused => "refused",
        RunOutcome::Cancelled => "cancelled",
        RunOutcome::LimitReached => "limit-reached",
    }
}

fn parse_outcome(name: &str) -> Result<RunOutcome, DecodeError> {
    match name {
        "completed" => Ok(RunOutcome::Completed),
        "failed" => Ok(RunOutcome::Failed),
        "refused" => Ok(RunOutcome::Refused),
        "cancelled" => Ok(RunOutcome::Cancelled),
        "limit-reached" => Ok(RunOutcome::LimitReached),
        _ => Err(DecodeError::InvalidField("outcome")),
    }
}

fn persistence_name(persistence: PersistenceState) -> &'static str {
    match persistence {
        PersistenceState::Ephemeral => "Ephemeral",
        PersistenceState::Saved => "Saved",
        PersistenceState::SaveFailed => "SaveFailed",
    }
}

fn parse_persistence(name: &str) -> Result<PersistenceState, DecodeError> {
    match name {
        "Ephemeral" | "ephemeral" => Ok(PersistenceState::Ephemeral),
        "Saved" | "saved" => Ok(PersistenceState::Saved),
        "SaveFailed" | "save-failed" => Ok(PersistenceState::SaveFailed),
        _ => Err(DecodeError::InvalidField("persistence")),
    }
}

fn status_name(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Succeeded => "Succeeded",
        ExecutionStatus::Failed => "Failed",
        ExecutionStatus::Denied => "Denied",
        ExecutionStatus::Cancelled => "Cancelled",
        ExecutionStatus::TimedOut => "TimedOut",
        ExecutionStatus::Interrupted => "Interrupted",
    }
}

fn parse_status(name: &str) -> Result<ExecutionStatus, DecodeError> {
    match name {
        "Succeeded" => Ok(ExecutionStatus::Succeeded),
        "Failed" => Ok(ExecutionStatus::Failed),
        "Denied" => Ok(ExecutionStatus::Denied),
        "Cancelled" => Ok(ExecutionStatus::Cancelled),
        "TimedOut" => Ok(ExecutionStatus::TimedOut),
        "Interrupted" => Ok(ExecutionStatus::Interrupted),
        _ => Err(DecodeError::InvalidField("status")),
    }
}

fn effect_name(effect: EffectState) -> &'static str {
    match effect {
        EffectState::NotStarted => "NotStarted",
        EffectState::KnownNotApplied => "KnownNotApplied",
        EffectState::KnownApplied => "KnownApplied",
        EffectState::Unknown => "Unknown",
    }
}

fn parse_effect(name: &str) -> Result<EffectState, DecodeError> {
    match name {
        "NotStarted" => Ok(EffectState::NotStarted),
        "KnownNotApplied" => Ok(EffectState::KnownNotApplied),
        "KnownApplied" => Ok(EffectState::KnownApplied),
        "Unknown" => Ok(EffectState::Unknown),
        _ => Err(DecodeError::InvalidField("effect")),
    }
}

fn evidence_name(evidence: Evidence) -> &'static str {
    match evidence {
        Evidence::HostObserved => "HostObserved",
        Evidence::PluginReported => "PluginReported",
        Evidence::Uncertain => "Uncertain",
    }
}

fn parse_evidence(name: &str) -> Result<Evidence, DecodeError> {
    match name {
        "HostObserved" => Ok(Evidence::HostObserved),
        "PluginReported" => Ok(Evidence::PluginReported),
        "Uncertain" => Ok(Evidence::Uncertain),
        _ => Err(DecodeError::InvalidField("evidence")),
    }
}

fn finality_name(finality: UsageFinality) -> &'static str {
    match finality {
        UsageFinality::Provisional => "Provisional",
        UsageFinality::Final => "Final",
    }
}

fn parse_finality(name: &str) -> Result<UsageFinality, DecodeError> {
    match name {
        "Provisional" => Ok(UsageFinality::Provisional),
        "Final" => Ok(UsageFinality::Final),
        _ => Err(DecodeError::InvalidField("finality")),
    }
}
