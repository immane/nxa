use super::*;

#[cfg(feature = "session-tasks-internal")]
pub(super) fn task_inspect_op(
    session: &SessionId,
    action: &str,
    task_id: Option<&str>,
    stream: Option<&str>,
    offset: u64,
) -> Op {
    Op::TaskInspect {
        session: session.clone(),
        action: action.to_owned(),
        task_id: task_id.map(str::to_owned),
        stream: stream.map(str::to_owned),
        offset,
    }
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn task_client_error(error: nxa_wire::ClientError) -> &'static str {
    match error {
        nxa_wire::ClientError::Timeout => "task request timed out",
        nxa_wire::ClientError::UnsupportedVersion { .. } => "task views unavailable",
        nxa_wire::ClientError::BackendExited
        | nxa_wire::ClientError::Exited { .. }
        | nxa_wire::ClientError::Io(_) => "task backend unavailable",
        nxa_wire::ClientError::StartupFailed { .. } | nxa_wire::ClientError::Protocol(_) => {
            "task protocol error"
        }
    }
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn task_id_is_valid(task_id: &str) -> bool {
    !task_id.is_empty()
        && task_id.len() <= MAX_TASK_ID_BYTES
        && !task_id.chars().any(char::is_control)
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn validate_task_request(
    action: &str,
    task_id: Option<&str>,
    stream: Option<&str>,
    offset: u64,
) -> Result<(), &'static str> {
    match action {
        "list" => {
            if task_id.is_some() || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "stop" => {
            if !task_id.is_some_and(task_id_is_valid) || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "output" => {
            if !task_id.is_some_and(task_id_is_valid) {
                return Err("invalid task arguments");
            }
            if !matches!(stream, None | Some("stdout" | "stderr")) {
                return Err("invalid task arguments");
            }
        }
        _ => return Err("invalid task action"),
    }
    Ok(())
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn finish_task_reply(
    action: &str,
    reply: Reply,
) -> Result<serde_json::Value, &'static str> {
    if reply.reply != nxa_core::CommandReply::Accepted {
        return Err("task request rejected");
    }
    if reply.error.is_some() {
        return Err("invalid task response");
    }
    let result = reply.result.ok_or("invalid task response")?;
    validate_task_result(action, &result)?;
    Ok(result)
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn validate_task_result(
    action: &str,
    result: &serde_json::Value,
) -> Result<(), &'static str> {
    match action {
        "list" => validate_task_list(result),
        "stop" => validate_task_snapshot(result),
        "output" => validate_task_page(result),
        _ => Err("invalid task action"),
    }
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn validate_task_list(result: &serde_json::Value) -> Result<(), &'static str> {
    let entries = result.as_array().ok_or("invalid task response")?;
    if entries.len() > MAX_TASK_LIST_ENTRIES {
        return Err("invalid task response");
    }
    for entry in entries {
        validate_task_snapshot(entry)?;
    }
    Ok(())
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn validate_task_snapshot(snapshot: &serde_json::Value) -> Result<(), &'static str> {
    let object = snapshot.as_object().ok_or("invalid task response")?;
    if !object
        .get("task_id")
        .and_then(serde_json::Value::as_str)
        .is_some_and(task_id_is_valid)
    {
        return Err("invalid task response");
    }
    let status = object
        .get("status")
        .and_then(serde_json::Value::as_str)
        .ok_or("invalid task response")?;
    if status.is_empty()
        || status.len() > MAX_TASK_STATUS_BYTES
        || status.chars().any(char::is_control)
    {
        return Err("invalid task response");
    }
    for field in ["run", "call"] {
        if let Some(value) = object.get(field)
            && !value.as_str().is_some_and(|text| {
                !text.is_empty()
                    && text.len() <= MAX_TASK_ID_BYTES
                    && !text.chars().any(char::is_control)
            })
        {
            return Err("invalid task response");
        }
    }
    for field in ["exit_code", "signal"] {
        if let Some(value) = object.get(field)
            && !value.is_null()
            && value.as_u64().is_none()
        {
            return Err("invalid task response");
        }
    }
    Ok(())
}
#[cfg(feature = "session-tasks-internal")]
pub(super) fn validate_task_page(page: &serde_json::Value) -> Result<(), &'static str> {
    let object = page.as_object().ok_or("invalid task response")?;
    let offset = object
        .get("offset")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let next = object
        .get("next")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let end = object
        .get("end")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let discarded = object
        .get("discarded")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let truncated = object
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .ok_or("invalid task response")?;
    let text = object
        .get("text")
        .and_then(serde_json::Value::as_str)
        .ok_or("invalid task response")?;
    if discarded > offset
        || offset > next
        || next > end
        || (truncated && (discarded == 0 || offset != discarded))
        || text.len() > MAX_TASK_PAGE_TEXT_BYTES
    {
        return Err("invalid task response");
    }
    Ok(())
}
pub(super) fn reply_to_response(request: nxa_core::RequestId, reply: Reply) -> CommandResponse {
    if let Some(result) = &reply.result
        && let Some(restored) = result.get("restored")
        && let Ok(decoded) = decode_command_response(restored)
    {
        return decoded;
    }
    if let Some(result) = &reply.result
        && result.get("request").is_some()
        && result.get("reply").is_some()
        && let Ok(decoded) = decode_command_response(result)
    {
        return decoded;
    }
    let run = reply
        .result
        .as_ref()
        .and_then(|result| result.get("run"))
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| RunId::new(raw).ok());
    let mut response = CommandResponse::new(request, reply.reply, run);
    if let Some(model) = reply
        .result
        .as_ref()
        .and_then(|result| result.get("model"))
        .and_then(serde_json::Value::as_str)
    {
        response = response.with_run_model(model.to_owned());
    }
    if let Some(error) = &reply.error
        && let Ok(agent) = error.to_agent_error()
    {
        response = response.with_error(agent);
    }
    response
}
pub(super) fn error_response(
    request: nxa_core::RequestId,
    error: &nxa_wire::ClientError,
) -> CommandResponse {
    CommandResponse::new(request, nxa_core::CommandReply::Rejected, None)
        .with_error(client_agent_error(error))
}
pub(super) fn client_agent_error(error: &nxa_wire::ClientError) -> AgentError {
    let (category, message) = match error {
        nxa_wire::ClientError::UnsupportedVersion { .. } => (
            ErrorCategory::UnsupportedCapability,
            "stdio backend does not support this operation",
        ),
        nxa_wire::ClientError::StartupFailed { .. } => {
            (ErrorCategory::Internal, "stdio backend startup failed")
        }
        nxa_wire::ClientError::Protocol(_) => {
            (ErrorCategory::Protocol, "stdio backend protocol error")
        }
        nxa_wire::ClientError::Exited { .. } | nxa_wire::ClientError::BackendExited => (
            ErrorCategory::UncertainOutcome,
            "backend exited; outcome unknown",
        ),
        nxa_wire::ClientError::Timeout => (ErrorCategory::Timeout, "stdio backend timed out"),
        nxa_wire::ClientError::Io(_) => (ErrorCategory::Internal, "stdio backend I/O failed"),
    };
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static stdio error message builds")
}
pub(super) fn steer_client_error(error: nxa_wire::ClientError) -> &'static str {
    match error {
        nxa_wire::ClientError::Timeout => "steering request timed out",
        nxa_wire::ClientError::UnsupportedVersion { .. } => STEER_UNSUPPORTED,
        nxa_wire::ClientError::BackendExited
        | nxa_wire::ClientError::Exited { .. }
        | nxa_wire::ClientError::Io(_) => "steering backend unavailable",
        nxa_wire::ClientError::StartupFailed { .. } | nxa_wire::ClientError::Protocol(_) => {
            "steering protocol error"
        }
    }
}
pub(super) fn steer_reply_error(reply: &Reply) -> &'static str {
    match reply.error.as_ref() {
        Some(error) if error.category == ErrorCategory::UnsupportedCapability => STEER_UNSUPPORTED,
        Some(error) if error.code == "invalid-steer-request" => "steering input is invalid",
        Some(error) if error.code == "unknown-target" => "the run no longer accepts steering",
        _ => "steering was rejected",
    }
}
pub(super) fn client_io_error(error: nxa_wire::ClientError) -> io::Error {
    io::Error::other(error.to_string())
}
pub(super) fn history_backend_error() -> AgentError {
    AgentError::new(
        ErrorCategory::StorageFailure,
        "history operation failed",
        RetryGuidance::DoNotRetry,
    )
    .expect("static history error message builds")
}
pub(super) fn history_reply_error(reply: &Reply) -> AgentError {
    reply
        .error
        .as_ref()
        .and_then(|error| error.to_agent_error().ok())
        .unwrap_or_else(history_backend_error)
}
pub(super) fn accepted_or_history_error(reply: &Reply) -> Result<(), AgentError> {
    if reply.reply == nxa_core::CommandReply::Accepted {
        Ok(())
    } else {
        Err(history_reply_error(reply))
    }
}
pub(super) fn selection_from_config(session_config: &SessionConfig) -> RunSelection {
    RunSelection::from_handle(Arc::new(Mutex::new(LiveSelection::from_session(
        session_config,
    ))))
}
/// Runs a client future on a private runtime. Used only where the existing
/// synchronous TUI boundary requires a blocking call.
pub(super) fn block_on_client<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .expect("private stdio runtime builds");
                runtime.block_on(future)
            })
            .join()
            .expect("private stdio runtime thread joins")
    })
}
/// Routes one decoded event to the control or data stream using the runtime's
/// authoritative classification, so EventMerger and reconciliation are reused.
pub(crate) fn event_channel(event: &RunEvent) -> EventChannel {
    if is_control_payload(event.payload()) {
        EventChannel::Control
    } else {
        EventChannel::Data
    }
}
