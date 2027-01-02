use super::*;

pub(super) fn request_bounded(
    peer: &Arc<dyn PeerCallbacks>,
    capability: &str,
    payload: Value,
    timeout: Duration,
    unavailable: &'static str,
) -> Result<Value, AgentError> {
    if !peer.live() || !peer.has(capability) {
        return Err(unavailable_error(unavailable));
    }
    if timeout.is_zero() {
        return Err(timeout_error());
    }
    ensure_payload_bound(&payload)?;
    let Some(result) = peer.call(capability, payload, timeout) else {
        return Err(unavailable_error(unavailable));
    };
    ensure_payload_bound(&result)?;
    Ok(result)
}
pub(super) fn ensure_payload_bound(value: &Value) -> Result<(), AgentError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| protocol_error("peer callback payload is invalid"))?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(limit_error("peer callback payload exceeds its size bound"));
    }
    Ok(())
}
pub(super) fn deadline_for(deadline: Option<Instant>, timeout: Duration) -> Option<Instant> {
    let configured = Instant::now().checked_add(timeout)?;
    Some(deadline.map_or(configured, |deadline| deadline.min(configured)))
}
pub(super) fn remaining_millis(deadline: Instant) -> Result<u64, AgentError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(timeout_error());
    }
    let millis = deadline.saturating_duration_since(now).as_millis();
    Ok(u64::try_from(millis).unwrap_or(u64::MAX).max(1))
}
pub(super) fn wait_poll_deadline(deadline: Instant) -> Result<(), AgentError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(timeout_error());
    }
    std::thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(now)));
    if Instant::now() >= deadline {
        return Err(timeout_error());
    }
    Ok(())
}
pub(super) fn only_allowed_keys(
    object: &Map<String, Value>,
    required: &[&str],
    optional: &[&str],
) -> Option<()> {
    for key in object.keys() {
        if !required.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
            return None;
        }
    }
    for key in required {
        if !object.contains_key(*key) {
            return None;
        }
    }
    Some(())
}
pub(super) fn string_field<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, AgentError> {
    object.get(key).and_then(Value::as_str).ok_or_else(invalid)
}
pub(super) fn u64_field(object: &Map<String, Value>, key: &str) -> Result<u64, AgentError> {
    object.get(key).and_then(Value::as_u64).ok_or_else(invalid)
}
pub(super) fn nullable_u64_field(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<u64>, AgentError> {
    match object.get(key) {
        Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(invalid),
        None => Err(invalid()),
    }
}
pub(super) fn encode_usage(usage: Usage) -> Value {
    let finality = match usage.finality() {
        UsageFinality::Provisional => "provisional",
        UsageFinality::Final => "final",
    };
    json!({
        "input_tokens": usage.input_tokens(),
        "output_tokens": usage.output_tokens(),
        "cache_read_input_tokens": usage.cache_read_input_tokens(),
        "cache_write_input_tokens": usage.cache_write_input_tokens(),
        "finality": finality,
    })
}
pub(super) fn execution_status_name(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Succeeded => "succeeded",
        ExecutionStatus::Failed => "failed",
        ExecutionStatus::Denied => "denied",
        ExecutionStatus::Cancelled => "cancelled",
        ExecutionStatus::TimedOut => "timed_out",
        ExecutionStatus::Interrupted => "interrupted",
    }
}
pub(super) fn parse_execution_status(value: &str) -> Option<ExecutionStatus> {
    match value {
        "succeeded" => Some(ExecutionStatus::Succeeded),
        "failed" => Some(ExecutionStatus::Failed),
        "denied" => Some(ExecutionStatus::Denied),
        "cancelled" => Some(ExecutionStatus::Cancelled),
        "timed_out" => Some(ExecutionStatus::TimedOut),
        "interrupted" => Some(ExecutionStatus::Interrupted),
        _ => None,
    }
}
pub(super) fn effect_state_name(effect: EffectState) -> &'static str {
    match effect {
        EffectState::NotStarted => "not_started",
        EffectState::KnownNotApplied => "known_not_applied",
        EffectState::KnownApplied => "known_applied",
        EffectState::Unknown => "unknown",
    }
}
pub(super) fn parse_effect_state(value: &str) -> Option<EffectState> {
    match value {
        "not_started" => Some(EffectState::NotStarted),
        "known_not_applied" => Some(EffectState::KnownNotApplied),
        "known_applied" => Some(EffectState::KnownApplied),
        "unknown" => Some(EffectState::Unknown),
        _ => None,
    }
}
pub(super) fn evidence_name(evidence: Evidence) -> &'static str {
    match evidence {
        Evidence::HostObserved => "host_observed",
        Evidence::PluginReported => "plugin_reported",
        Evidence::Uncertain => "uncertain",
    }
}
pub(super) fn parse_finish_reason(value: &str) -> Option<FinishReason> {
    match value {
        "stop" => Some(FinishReason::Stop),
        "tool_calls" => Some(FinishReason::ToolCalls),
        "output_limit" => Some(FinishReason::OutputLimit),
        "refusal" => Some(FinishReason::Refusal),
        "incomplete" => Some(FinishReason::Incomplete),
        _ => None,
    }
}
pub(super) fn parse_error_category(value: &str) -> Option<ErrorCategory> {
    match value {
        "invalid-input" => Some(ErrorCategory::InvalidInput),
        "unsupported-capability" => Some(ErrorCategory::UnsupportedCapability),
        "authentication" => Some(ErrorCategory::Authentication),
        "permission-denied" => Some(ErrorCategory::PermissionDenied),
        "rate-limited" => Some(ErrorCategory::RateLimited),
        "protocol" => Some(ErrorCategory::Protocol),
        "timeout" => Some(ErrorCategory::Timeout),
        "cancelled" => Some(ErrorCategory::Cancelled),
        "resource-limit" => Some(ErrorCategory::ResourceLimit),
        "unavailable" => Some(ErrorCategory::Unavailable),
        "tool-failure" => Some(ErrorCategory::ToolFailure),
        "storage-failure" => Some(ErrorCategory::StorageFailure),
        "uncertain-outcome" => Some(ErrorCategory::UncertainOutcome),
        "internal" => Some(ErrorCategory::Internal),
        _ => None,
    }
}
pub(super) fn parse_retry_guidance(value: &str) -> Option<RetryGuidance> {
    match value {
        "do_not_retry" => Some(RetryGuidance::DoNotRetry),
        "retry_after_backoff" => Some(RetryGuidance::RetryAfterBackoff),
        "safe_to_retry" => Some(RetryGuidance::SafeToRetry),
        _ => None,
    }
}
pub(super) fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}
pub(super) fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let (pairs, tail) = text.as_bytes().as_chunks::<2>();
    if !tail.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        bytes.push((high << 4) | low);
    }
    Some(bytes)
}
pub(super) fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
pub(super) fn port_error(category: ErrorCategory, message: &'static str) -> AgentError {
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static safe peer port diagnostic")
}
pub(super) fn invalid() -> AgentError {
    protocol_error("peer callback payload is invalid")
}
pub(super) fn protocol_error(message: &'static str) -> AgentError {
    port_error(ErrorCategory::Protocol, message)
}
pub(super) fn unavailable_error(message: &'static str) -> AgentError {
    port_error(ErrorCategory::Unavailable, message)
}
pub(super) fn timeout_error() -> AgentError {
    port_error(ErrorCategory::Timeout, "peer callback deadline exceeded")
}
pub(super) fn limit_error(message: &'static str) -> AgentError {
    port_error(ErrorCategory::ResourceLimit, message)
}
