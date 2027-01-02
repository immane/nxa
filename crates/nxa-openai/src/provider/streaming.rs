use super::*;

/// Drives one response: reads the head, maps non-success statuses without
/// touching the body, then either feeds SSE chunks to the live parser (with
/// provisional sink delivery) or accumulates a plain body to EOF under the
/// byte cap.
pub(super) fn stream_response(
    source: &mut dyn ChunkSource,
    deadline: Option<Instant>,
    context: &ProviderContext,
    sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    protocol: ProtocolKind,
    recover_missing_tool_id: bool,
) -> Vec<ProviderEvent> {
    let mut head_buf = Vec::new();
    let body_start = loop {
        if head_buf.len() > MAX_HEAD_BYTES {
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider response failed",
            )];
        }
        match source.next_chunk(quantum_for(deadline), deadline, context) {
            Err(failure) => return vec![failure],
            Ok(None) => {
                return vec![retryable_phase_error(
                    ErrorCategory::Protocol,
                    "provider response failed",
                    "response_head",
                )];
            }
            Ok(Some(bytes)) => {
                head_buf.extend_from_slice(&bytes);
                if let Some(end) = find_head_end(&head_buf) {
                    break head_buf.split_off(end);
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&head_buf).into_owned();
    let status: u16 = match head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
    {
        Some(status) => status,
        None => {
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider response failed",
            )];
        }
    };
    if !(200..300).contains(&status) {
        return vec![status_error_with_head(status, &head)];
    }
    if !head.to_ascii_lowercase().contains("text/event-stream") {
        let mut body = body_start;
        loop {
            match source.next_chunk(quantum_for(deadline), deadline, context) {
                Err(failure) => return vec![failure],
                Ok(None) => break,
                Ok(Some(bytes)) => {
                    body.extend_from_slice(&bytes);
                    if body.len() > MAX_RESPONSE_BYTES {
                        return vec![provider_error(
                            ErrorCategory::ResourceLimit,
                            "provider response is too large",
                        )];
                    }
                }
            }
        }
        if let Some(length) = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        }) && body.len() < length
        {
            return vec![retryable_phase_error(
                ErrorCategory::Protocol,
                "provider response ended early",
                "response_body",
            )];
        }
        let body = decode_body(&head, &body);
        let events = events_for_protocol(status, &head, &body, protocol, recover_missing_tool_id);
        if matches!(events.as_slice(), [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Protocol)
            && serde_json::from_slice::<Value>(&body).is_err_and(|error| error.is_eof())
        {
            return vec![retryable_phase_error(
                ErrorCategory::Protocol,
                "provider response ended early",
                "response_body",
            )];
        }
        return events;
    }
    let chunked = head.to_ascii_lowercase().contains("chunked");
    if protocol != ProtocolKind::ChatCompletions {
        let mut live = ProtocolSseLive::new(chunked, protocol);
        if !body_start.is_empty() {
            match live.feed(&body_start, sink) {
                Ok(Some(batch)) => return batch,
                Ok(None) => {}
                Err(failure) => return failure,
            }
        }
        loop {
            match source.next_chunk(quantum_for(deadline), deadline, context) {
                Err(failure) => return vec![failure],
                Ok(None) => {
                    return vec![retryable_phase_error(
                        ErrorCategory::Protocol,
                        "provider stream ended without termination",
                        "response_stream",
                    )];
                }
                Ok(Some(bytes)) => match live.feed(&bytes, sink) {
                    Ok(Some(batch)) => return batch,
                    Ok(None) => {}
                    Err(failure) => return failure,
                },
            }
        }
    }
    let mut live = SseLive::new(chunked, recover_missing_tool_id);
    if !body_start.is_empty() {
        match live.feed(&body_start, sink) {
            Ok(Some(batch)) => return batch,
            Ok(None) => {}
            Err(failure) => return failure,
        }
    }
    loop {
        match source.next_chunk(quantum_for(deadline), deadline, context) {
            Err(failure) => return vec![failure],
            Ok(None) => {
                return vec![retryable_phase_error(
                    ErrorCategory::Protocol,
                    "provider stream ended without termination",
                    "response_stream",
                )];
            }
            Ok(Some(bytes)) => match live.feed(&bytes, sink) {
                Ok(Some(batch)) => return batch,
                Ok(None) => {}
                Err(failure) => return failure,
            },
        }
    }
}
/// Cancellation-first liveness check shared by both sources.
pub(super) fn check_live(
    context: &ProviderContext,
    deadline: Option<Instant>,
) -> Result<(), ProviderEvent> {
    if context.is_cancelled() {
        return Err(provider_error(
            ErrorCategory::Cancelled,
            "provider call was cancelled",
        ));
    }
    if deadline.is_some_and(|at| Instant::now() >= at) {
        return Err(provider_error(
            ErrorCategory::Timeout,
            "provider response timed out",
        ));
    }
    Ok(())
}
/// One blocking wait bound: the poll quantum, truncated by the deadline.
pub(super) fn quantum_for(deadline: Option<Instant>) -> Duration {
    match deadline {
        Some(at) => READ_QUANTUM.min(at.saturating_duration_since(Instant::now())),
        None => READ_QUANTUM,
    }
}
