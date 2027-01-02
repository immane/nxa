use super::*;

pub(super) fn decode_tool_handle(value: &Value) -> Result<String, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["handle"], &[]).ok_or_else(invalid)?;
    let handle = string_field(object, "handle")?;
    if !valid_opaque_id(handle) {
        return Err(invalid());
    }
    Ok(handle.to_owned())
}
pub(super) fn parse_tool_pull(value: Value, handle: &str) -> Result<ToolPull, AgentError> {
    let mut object = match value {
        Value::Object(object) => object,
        _ => return Err(invalid()),
    };
    if object.contains_key("pending") {
        only_allowed_keys(&object, &["handle", "pending"], &[]).ok_or_else(invalid)?;
        if string_field(&object, "handle")? != handle
            || object.get("pending").and_then(Value::as_bool) != Some(true)
        {
            return Err(invalid());
        }
        return Ok(ToolPull::Pending);
    }
    only_allowed_keys(&object, &["handle", "outcome"], &[]).ok_or_else(invalid)?;
    if string_field(&object, "handle")? != handle {
        return Err(invalid());
    }
    let outcome = object.remove("outcome").ok_or_else(invalid)?;
    Ok(ToolPull::Outcome(outcome))
}
pub(super) fn decode_tool_outcome(
    value: &Value,
    spec: &ToolSpec,
    budget: usize,
) -> Result<ToolOutcome, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(
        object,
        &[
            "tool",
            "revision",
            "status",
            "effect",
            "content",
            "truncated",
        ],
        &[],
    )
    .ok_or_else(invalid)?;
    if string_field(object, "tool")? != spec.id().name() {
        return Err(invalid());
    }
    if u64_field(object, "revision")? != u64::from(spec.id().revision()) {
        return Err(invalid());
    }
    let status = parse_execution_status(string_field(object, "status")?).ok_or_else(invalid)?;
    let effect = parse_effect_state(string_field(object, "effect")?).ok_or_else(invalid)?;
    let content = string_field(object, "content")?;
    let truncated = object
        .get("truncated")
        .and_then(Value::as_bool)
        .ok_or_else(invalid)?;
    let outcome = ToolOutcome::new(status, effect, Evidence::PluginReported, content, truncated)
        .map_err(|_| invalid())?;
    outcome.enforce_budget(budget).map_err(|_| invalid())
}
pub(super) fn encode_tool_call(call: &ToolCall) -> Value {
    json!({
        "run": call.run().as_str(),
        "turn": call.turn().as_str(),
        "call": call.call().as_str(),
        "tool": encode_tool_id(call.tool()),
        "arguments_json": call.args().as_str(),
    })
}
pub(super) fn encode_tool_id(tool: &ToolId) -> Value {
    json!({"name": tool.name(), "revision": tool.revision()})
}
pub(super) fn encode_outcome(outcome: &ToolOutcome) -> Value {
    json!({
        "status": execution_status_name(outcome.status()),
        "effect": effect_state_name(outcome.effect()),
        "evidence": evidence_name(outcome.evidence()),
        "content": outcome.content(),
        "truncated": outcome.is_truncated(),
    })
}
pub(super) fn wait_tool_poll(context: &ToolContext, deadline: Instant) -> Result<(), AgentError> {
    context.check_active()?;
    wait_poll_deadline(deadline)
}
pub(super) fn tool_outcome(
    status: ExecutionStatus,
    effect: EffectState,
    evidence: Evidence,
    content: &'static str,
) -> ToolOutcome {
    ToolOutcome::new(status, effect, evidence, content, false)
        .expect("static safe peer tool outcome")
}
pub(super) fn tool_denied(message: &'static str) -> ToolOutcome {
    tool_outcome(
        ExecutionStatus::Denied,
        EffectState::NotStarted,
        Evidence::HostObserved,
        message,
    )
}
pub(super) fn tool_before_dispatch(error: AgentError) -> ToolOutcome {
    match error.category() {
        ErrorCategory::Cancelled => tool_outcome(
            ExecutionStatus::Cancelled,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "peer tool call cancelled before dispatch",
        ),
        ErrorCategory::Timeout => tool_outcome(
            ExecutionStatus::TimedOut,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "peer tool deadline passed before dispatch",
        ),
        _ => tool_outcome(
            ExecutionStatus::Failed,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "peer tool request was refused before dispatch",
        ),
    }
}
pub(super) fn tool_after_dispatch(error: AgentError) -> ToolOutcome {
    match error.category() {
        ErrorCategory::Cancelled => tool_outcome(
            ExecutionStatus::Cancelled,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool call cancelled; effects are unconfirmed",
        ),
        ErrorCategory::Timeout => tool_outcome(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool deadline exceeded; effects are unconfirmed",
        ),
        ErrorCategory::Protocol => tool_outcome(
            ExecutionStatus::Interrupted,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool response was malformed; effects are unconfirmed",
        ),
        _ => tool_outcome(
            ExecutionStatus::Interrupted,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool callback was lost; effects are unconfirmed",
        ),
    }
}
