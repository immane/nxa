use super::*;

/// Finds the end of an HTTP head (`\r\n\r\n`), as an exclusive byte offset.
pub(super) fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}
/// Folds one `data:` payload into the accumulator. Chunks without a first
/// choice (usage-only trailers) contribute only usage. Tool-call fragments
/// accumulate per index across chunks: an id or name that arrives in an
/// early chunk joins arguments that arrive later, so split servers parse;
/// a structurally unusable candidate still fails at finalization, never
/// dispatches partially.
pub(super) fn apply_sse_data(
    acc: &mut SseAccum,
    payload: &str,
    live: bool,
) -> Result<SseApplied, Vec<ProviderEvent>> {
    let invalid = || {
        vec![provider_error(
            ErrorCategory::Protocol,
            "provider reply is not valid JSON",
        )]
    };
    let chunk: Value = serde_json::from_str(payload).map_err(|_| invalid())?;
    let choice = chunk
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first());
    let calls = choice
        .and_then(|choice| choice.get("delta"))
        .and_then(|delta| delta.get("tool_calls"))
        .and_then(Value::as_array);
    if live && let Some(calls) = calls {
        // Check the whole record before admitting any provisional output.
        let mut new_indices = Vec::new();
        for call in calls {
            if let Some(index) = call.get("index").and_then(Value::as_u64)
                && !acc.fragments.contains_key(&index)
                && !new_indices.contains(&index)
            {
                if acc.fragments.len() + new_indices.len() >= MAX_SSE_TOOL_IDENTITIES {
                    return Err(too_many_tool_identities());
                }
                new_indices.push(index);
            }
        }
    }
    let usage = usage_of(&chunk);
    if chunk.get("usage").is_some() {
        if usage.0.is_some() {
            acc.input = usage.0;
        }
        if usage.1.is_some() {
            acc.output = usage.1;
        }
        if usage.2.is_some() {
            acc.cache_read = usage.2;
        }
        if usage.3.is_some() {
            acc.cache_write = usage.3;
        }
    }
    let mut applied = SseApplied {
        content: String::new(),
        reasoning: String::new(),
        usage_present: chunk.get("usage").is_some(),
    };
    let Some(choice) = choice else {
        return Ok(applied);
    };
    if !acc.reason.is_empty() {
        // Some OpenAI-compatible gateways (for example Kilo) repeat the
        // terminal finish_reason on a usage-only chunk with an empty delta.
        // Accept that exact no-payload shape; any content, reasoning or tool
        // fragment after completion remains a protocol failure.
        let duplicate_terminal = choice.get("finish_reason").and_then(Value::as_str)
            == Some(acc.reason.as_str())
            && choice.get("delta").is_none_or(|delta| {
                delta.as_object().is_some_and(|fields| {
                    fields.iter().all(|(key, value)| match key.as_str() {
                        "role" => value.as_str() == Some("assistant"),
                        "content" | "reasoning" | "reasoning_content" => {
                            value.is_null() || value.as_str() == Some("")
                        }
                        _ => false,
                    })
                })
            });
        if !duplicate_terminal {
            return Err(vec![provider_error(
                ErrorCategory::Protocol,
                "provider choice follows its finish reason",
            )]);
        }
        return Ok(applied);
    }
    if let Some(next) = choice.get("finish_reason").and_then(Value::as_str)
        && !next.is_empty()
    {
        acc.reason = next.to_owned();
    }
    let Some(delta) = choice.get("delta") else {
        return Ok(applied);
    };
    if let Some(fragment) = delta.get("content").and_then(Value::as_str) {
        acc.text.push_str(fragment);
        applied.content.push_str(fragment);
    }
    // Thinking-mode trace. Vendors disagree on the
    // field name (DeepSeek `reasoning_content`, Ollama `reasoning`), so
    // both feed the same accumulator.
    if let Some(trace) = delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .and_then(Value::as_str)
    {
        acc.reasoning.push_str(trace);
        applied.reasoning.push_str(trace);
    }
    if let Some(calls) = calls {
        for call in calls {
            let index = call.get("index").and_then(Value::as_u64).ok_or_else(|| {
                vec![provider_error(
                    ErrorCategory::Protocol,
                    "provider tool fragment is missing its index",
                )]
            })?;
            let entry = acc.fragments.entry(index).or_default();
            if let Some(id) = call.get("id").and_then(Value::as_str) {
                entry.id.push_str(id);
            }
            if let Some(function) = call.get("function") {
                if let Some(name) = function.get("name").and_then(Value::as_str) {
                    entry.name.push_str(name);
                }
                match function.get("arguments") {
                    None => {}
                    Some(Value::String(fragment)) => entry.arguments.push_str(fragment),
                    Some(_) => {
                        return Err(vec![provider_error(
                            ErrorCategory::Protocol,
                            "provider reply tool call arguments are invalid",
                        )]);
                    }
                }
            }
        }
    }
    Ok(applied)
}
/// Builds the authoritative batch from aggregated SSE state: at most one
/// text delta at `item-0`, the complete thinking trace (when the vendor
/// sent one), calls numbered from `item-1`, then exactly one terminal.
pub(super) fn finalize_sse(acc: &SseAccum, recover_missing_tool_id: bool) -> Vec<ProviderEvent> {
    if acc.text.len()
        + acc.reasoning.len()
        + acc
            .fragments
            .values()
            .map(|call| call.arguments.len())
            .sum::<usize>()
        > MAX_RESPONSE_BYTES
    {
        return vec![provider_error(
            ErrorCategory::ResourceLimit,
            "provider response is too large",
        )];
    }
    let mut events = Vec::new();
    if !acc.text.is_empty() {
        events.push(ProviderEvent::TextDelta {
            item_key: "item-0".to_owned(),
            text: acc.text.clone(),
        });
    }
    if !acc.reasoning.is_empty() {
        events.push(ProviderEvent::ReasoningDelta {
            text: acc.reasoning.clone(),
        });
    }
    let mut ready = Vec::new();
    for (position, (index, call)) in acc.fragments.iter().enumerate() {
        let item_key = format!("item-{}", position + 1);
        // Shape-only triage before identity validation: an empty id or name
        // means fragments never arrived, which is a different vendor shape
        // problem than a malformed identifier. No values are echoed.
        if call.id.is_empty() {
            if acc.reason == "length" {
                // Preserve progress, never candidates, when truncation cuts
                // off the identity. Otherwise this can look reasoning-only.
                events.extend(acc.fragments.values().enumerate().map(|(i, fragment)| {
                    ProviderEvent::ToolCallDelta {
                        item_key: format!("item-{}", i + 1),
                        assembled_bytes: fragment.arguments.len(),
                    }
                }));
                ready.clear();
                break;
            }
            // An official DeepSeek turn that finished with a malformed tool
            // call can be retried by the runtime. No candidates are released,
            // and SafeToRetry avoids a second schedule in the adapter.
            if recover_missing_tool_id && acc.reason == "tool_calls" {
                let mut correlation = CorrelationData::new();
                correlation
                    .push("phase", "tool_calls_missing_id")
                    .expect("static tool-call phase is safe");
                correlation
                    .push("tool_index", index.to_string())
                    .expect("numeric tool index is safe");
                return vec![ProviderEvent::Failed(
                    AgentError::with_correlation(
                        ErrorCategory::Protocol,
                        "provider reply tool call is missing an id",
                        correlation,
                        RetryGuidance::SafeToRetry,
                    )
                    .expect("static safe provider message builds"),
                )];
            }
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider reply tool call is missing an id",
            )];
        }
        if call.name.is_empty() {
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider reply tool call is missing a name",
            )];
        }
        match CallCandidate::new(
            item_key,
            call.id.clone(),
            call.name.clone(),
            call.arguments.clone(),
        ) {
            Ok(candidate) => ready.push(ProviderEvent::ToolCallReady(candidate)),
            Err(_) => return vec![candidate_error(call.arguments.len())],
        }
    }
    events.extend(ready.iter().cloned());
    match terminal_for(
        &acc.reason,
        !ready.is_empty(),
        acc.input,
        acc.output,
        acc.cache_read,
        acc.cache_write,
    ) {
        Ok(terminal) => {
            events.push(terminal);
            events
        }
        Err(failure) => failure,
    }
}
pub(super) fn too_many_tool_identities() -> Vec<ProviderEvent> {
    vec![provider_error(
        ErrorCategory::ResourceLimit,
        "provider response has too many tool identities",
    )]
}
/// True when the reply looks like an SSE stream: either the head declares
/// `text/event-stream` or the trimmed body opens with a `data:` line.
pub(super) fn is_sse(head: &str, body: &[u8]) -> bool {
    if head.to_ascii_lowercase().contains("text/event-stream") {
        return true;
    }
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    trimmed.starts_with("data:")
}
pub(super) fn events_for_protocol(
    status: u16,
    head: &str,
    body: &[u8],
    protocol: ProtocolKind,
    recover_missing_tool_id: bool,
) -> Vec<ProviderEvent> {
    if !(200..300).contains(&status) {
        return vec![status_error(status)];
    }
    if protocol == ProtocolKind::ChatCompletions {
        // Some servers omit the SSE content type or ignore `stream: true`.
        return if is_sse(head, body) {
            events_for_sse(body, recover_missing_tool_id)
        } else {
            events_for_json(body)
        };
    }
    if is_sse(head, body) {
        return vec![provider_error(
            ErrorCategory::Protocol,
            "provider stream parser is not available for this protocol response",
        )];
    }
    let value: Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(_) => {
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider reply is not valid JSON",
            )];
        }
    };
    match protocol {
        ProtocolKind::OpenAiResponses => events_for_responses(&value),
        ProtocolKind::AnthropicMessages => events_for_anthropic(&value),
        ProtocolKind::ChatCompletions => unreachable!(),
    }
}
pub(super) fn events_for_responses(reply: &Value) -> Vec<ProviderEvent> {
    if reply.get("status").and_then(Value::as_str) == Some("failed") {
        return vec![provider_error(
            ErrorCategory::Protocol,
            "provider response failed",
        )];
    }
    let mut events = Vec::new();
    let mut call_count = 0usize;
    let mut refusal = false;
    let Some(output) = reply.get("output").and_then(Value::as_array) else {
        return vec![provider_error(
            ErrorCategory::Protocol,
            "provider reply has no output",
        )];
    };
    let status = reply.get("status").and_then(Value::as_str);
    for item in output {
        match item.get("type").and_then(Value::as_str) {
            Some("reasoning") => {
                return vec![provider_error(
                    ErrorCategory::UnsupportedCapability,
                    "Responses reasoning items cannot be replayed faithfully",
                )];
            }
            Some("message") => {
                if let Some(parts) = item.get("content").and_then(Value::as_array) {
                    for part in parts {
                        if part.get("type").and_then(Value::as_str) == Some("reasoning") {
                            return vec![provider_error(
                                ErrorCategory::UnsupportedCapability,
                                "Responses reasoning items cannot be replayed faithfully",
                            )];
                        }
                        refusal |= part.get("type").and_then(Value::as_str) == Some("refusal");
                        if let Some(text) = part.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            events.push(ProviderEvent::TextDelta {
                                item_key: "item-0".to_owned(),
                                text: text.to_owned(),
                            });
                        }
                    }
                }
            }
            Some("function_call") => {
                // An incomplete response may contain a partial tool proposal.
                // Never expose it as dispatchable work.
                if status != Some("completed") {
                    continue;
                }
                if call_count >= MAX_SSE_TOOL_IDENTITIES {
                    return vec![provider_error(
                        ErrorCategory::ResourceLimit,
                        "provider response has too many tool identities",
                    )];
                }
                let Some(id) = item.get("call_id").and_then(Value::as_str) else {
                    return vec![provider_error(
                        ErrorCategory::Protocol,
                        "provider call identity is invalid",
                    )];
                };
                let Some(name) = item.get("name").and_then(Value::as_str) else {
                    return vec![provider_error(
                        ErrorCategory::Protocol,
                        "provider call identity is invalid",
                    )];
                };
                let Some(arguments) = item.get("arguments").and_then(Value::as_str) else {
                    return vec![provider_error(
                        ErrorCategory::Protocol,
                        "provider call arguments are invalid",
                    )];
                };
                let candidate = match CallCandidate::new(
                    format!("item-{}", call_count + 1),
                    id,
                    name,
                    arguments,
                ) {
                    Ok(candidate) => candidate,
                    Err(_) => return vec![candidate_error(arguments.len())],
                };
                call_count += 1;
                events.push(ProviderEvent::ToolCallReady(candidate));
            }
            _ => {}
        }
    }
    let usage = reply.get("usage");
    let input = usage
        .and_then(|usage| usage.get("input_tokens"))
        .and_then(Value::as_u64);
    let output = usage
        .and_then(|usage| usage.get("output_tokens"))
        .and_then(Value::as_u64);
    let cache_read = usage
        .and_then(|usage| usage.pointer("/input_tokens_details/cached_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| {
            usage
                .and_then(|usage| usage.get("cache_read_input_tokens"))
                .and_then(Value::as_u64)
        })
        .or_else(|| {
            usage
                .and_then(|usage| usage.get("prompt_cache_hit_tokens"))
                .and_then(Value::as_u64)
        });
    let cache_write = usage
        .and_then(|usage| usage.get("cache_creation_input_tokens"))
        .and_then(Value::as_u64);
    let reason = if status == Some("incomplete") {
        if reply
            .pointer("/incomplete_details/reason")
            .and_then(Value::as_str)
            == Some("max_output_tokens")
        {
            FinishReason::OutputLimit
        } else {
            FinishReason::Incomplete
        }
    } else if status != Some("completed") {
        FinishReason::Incomplete
    } else if call_count > 0 {
        FinishReason::ToolCalls
    } else if refusal {
        FinishReason::Refusal
    } else {
        FinishReason::Stop
    };
    events.push(ProviderEvent::TurnFinished(TurnFinished::new(
        reason,
        Usage::new(input, output, UsageFinality::Final).with_cache(cache_read, cache_write),
        None,
    )));
    events
}
pub(super) fn events_for_anthropic(reply: &Value) -> Vec<ProviderEvent> {
    if reply.get("type").and_then(Value::as_str) != Some("message") {
        return vec![provider_error(
            ErrorCategory::Protocol,
            "provider reply has no message",
        )];
    }
    let mut events = Vec::new();
    let mut call_count = 0usize;
    if let Some(content) = reply.get("content").and_then(Value::as_array) {
        for block in content {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        events.push(ProviderEvent::TextDelta {
                            item_key: "item-0".to_owned(),
                            text: text.to_owned(),
                        });
                    }
                }
                Some("thinking") | Some("redacted_thinking") => {
                    return vec![provider_error(
                        ErrorCategory::UnsupportedCapability,
                        "Messages thinking blocks cannot be replayed faithfully",
                    )];
                }
                Some("tool_use") => {
                    if call_count >= MAX_SSE_TOOL_IDENTITIES {
                        return vec![provider_error(
                            ErrorCategory::ResourceLimit,
                            "provider response has too many tool identities",
                        )];
                    }
                    let (Some(id), Some(name), Some(input)) = (
                        block.get("id").and_then(Value::as_str),
                        block.get("name").and_then(Value::as_str),
                        block.get("input"),
                    ) else {
                        return vec![provider_error(
                            ErrorCategory::Protocol,
                            "provider call is invalid",
                        )];
                    };
                    let arguments = input.to_string();
                    let argument_bytes = arguments.len();
                    let candidate = match CallCandidate::new(
                        format!("item-{}", call_count + 1),
                        id,
                        name,
                        arguments,
                    ) {
                        Ok(candidate) => candidate,
                        Err(_) => return vec![candidate_error(argument_bytes)],
                    };
                    call_count += 1;
                    events.push(ProviderEvent::ToolCallReady(candidate));
                }
                _ => {}
            }
        }
    }
    let usage = reply.get("usage");
    let input = usage
        .and_then(|usage| usage.get("input_tokens"))
        .and_then(Value::as_u64);
    let output = usage
        .and_then(|usage| usage.get("output_tokens"))
        .and_then(Value::as_u64);
    let cache_read = usage
        .and_then(|usage| usage.get("cache_read_input_tokens"))
        .and_then(Value::as_u64);
    let cache_write = usage
        .and_then(|usage| usage.get("cache_creation_input_tokens"))
        .and_then(Value::as_u64);
    let reason = match reply.get("stop_reason").and_then(Value::as_str) {
        Some("end_turn") | Some("stop_sequence") => FinishReason::Stop,
        Some("tool_use") if call_count > 0 => FinishReason::ToolCalls,
        Some("tool_use") => {
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider claimed tool use without items",
            )];
        }
        Some("max_tokens") => FinishReason::OutputLimit,
        Some("refusal") => FinishReason::Refusal,
        Some(_) => FinishReason::Incomplete,
        None => {
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider reply is incomplete",
            )];
        }
    };
    events.push(ProviderEvent::TurnFinished(TurnFinished::new(
        reason,
        Usage::new(input, output, UsageFinality::Final).with_cache(cache_read, cache_write),
        None,
    )));
    events
}
/// Aggregates one SSE stream into the same batch shape as [`events_for_json`]:
/// streamed `delta.content` fragments concatenate to one `item-0` delta and
/// per-index `delta.tool_calls` fragments assemble before any candidate is
/// built. A strict `[DONE]` terminator is required; its absence is a
/// `Protocol` truncation, never an implied stop.
pub(super) fn events_for_sse(body: &[u8], recover_missing_tool_id: bool) -> Vec<ProviderEvent> {
    let text = String::from_utf8_lossy(body);
    let mut acc = SseAccum::default();
    let mut done = false;
    for line in text.lines() {
        let line = line.trim();
        let Some(payload) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = payload.trim();
        if payload == "[DONE]" {
            done = true;
            break;
        }
        if payload.is_empty() {
            continue;
        }
        if let Err(failure) = apply_sse_data(&mut acc, payload, false) {
            return failure;
        }
    }
    if !done {
        return vec![provider_error(
            ErrorCategory::Protocol,
            "provider stream ended without termination",
        )];
    }
    finalize_sse(&acc, recover_missing_tool_id)
}
pub(super) fn events_for_json(body: &[u8]) -> Vec<ProviderEvent> {
    let reply: Value = match serde_json::from_slice(body) {
        Ok(reply) => reply,
        Err(_) => {
            return vec![provider_error(
                ErrorCategory::Protocol,
                "provider reply is not valid JSON",
            )];
        }
    };
    let message = reply
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"));
    let Some(message) = message else {
        return vec![provider_error(
            ErrorCategory::Protocol,
            "provider reply has no message",
        )];
    };
    let mut events = Vec::new();
    if let Some(text) = message.get("content").and_then(Value::as_str)
        && !text.is_empty()
    {
        events.push(ProviderEvent::TextDelta {
            item_key: "item-0".to_owned(),
            text: text.to_owned(),
        });
    }
    if let Some(trace) = message
        .get("reasoning_content")
        .or_else(|| message.get("reasoning"))
        .and_then(Value::as_str)
        && !trace.is_empty()
    {
        events.push(ProviderEvent::ReasoningDelta {
            text: trace.to_owned(),
        });
    }
    let calls: Vec<(String, String, String)> = match message.get("tool_calls") {
        None => Vec::new(),
        Some(Value::Array(calls)) => {
            let mut parsed = Vec::with_capacity(calls.len());
            for call in calls {
                // Each check reports which shape failed so a vendor deviation
                // points at its field. Diagnostics are static: no values,
                // keys, or fragments are echoed.
                let Some(id) = call.get("id").and_then(Value::as_str) else {
                    return vec![provider_error(
                        ErrorCategory::InvalidInput,
                        "provider reply tool call is missing an id",
                    )];
                };
                let Some(function) = call.get("function") else {
                    return vec![provider_error(
                        ErrorCategory::InvalidInput,
                        "provider reply tool call is missing a function",
                    )];
                };
                let Some(name) = function.get("name").and_then(Value::as_str) else {
                    return vec![provider_error(
                        ErrorCategory::InvalidInput,
                        "provider reply tool call name is invalid",
                    )];
                };
                let Some(arguments) = function.get("arguments").and_then(Value::as_str) else {
                    return vec![provider_error(
                        ErrorCategory::InvalidInput,
                        "provider reply tool call arguments are invalid",
                    )];
                };
                parsed.push((id.to_owned(), name.to_owned(), arguments.to_owned()));
            }
            parsed
        }
        Some(_) => {
            return vec![provider_error(
                ErrorCategory::InvalidInput,
                "provider reply tool calls are invalid",
            )];
        }
    };
    let mut ready = Vec::new();
    for (index, (id, name, arguments)) in calls.iter().enumerate() {
        let item_key = format!("item-{}", index + 1);
        match CallCandidate::new(item_key, id.clone(), name.clone(), arguments.clone()) {
            Ok(candidate) => ready.push(ProviderEvent::ToolCallReady(candidate)),
            Err(_) => return vec![candidate_error(arguments.len())],
        }
    }
    events.extend(ready.iter().cloned());
    let reason = reply
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("finish_reason"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let (input, output, cache_read, cache_write) = usage_of(&reply);
    match terminal_for(
        reason,
        !ready.is_empty(),
        input,
        output,
        cache_read,
        cache_write,
    ) {
        Ok(terminal) => {
            events.push(terminal);
            events
        }
        Err(failure) => failure,
    }
}
/// Reads per-request counters and best-effort prompt-cache observations from
/// one Chat Completions chunk. Cache fields are independent counters; cached
/// input may already be included in the prompt count. Providers name the same
/// observation differently, so alternate fields are tried without summing
/// them: double counting would overstate reuse.
pub(super) fn usage_of(chunk: &Value) -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
    let Some(usage) = chunk.get("usage") else {
        return (None, None, None, None);
    };
    let cache_read = usage
        .pointer("/prompt_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
        .or_else(|| usage.get("cache_read_input_tokens").and_then(Value::as_u64))
        .or_else(|| usage.get("prompt_cache_hit_tokens").and_then(Value::as_u64));
    let cache_write = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64);
    (
        usage.get("prompt_tokens").and_then(Value::as_u64),
        usage.get("completion_tokens").and_then(Value::as_u64),
        cache_read,
        cache_write,
    )
}
/// Builds the terminal event shared by the JSON and SSE shapes. Returns the
/// failure event (as `Err`-style early return value) when a claimed
/// `tool_calls` finish carries no parsed candidate.
pub(super) fn terminal_for(
    reason: &str,
    has_calls: bool,
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
) -> Result<ProviderEvent, Vec<ProviderEvent>> {
    let claimed_tool_calls = reason == "tool_calls";
    let finish = match reason {
        "stop" => FinishReason::Stop,
        "tool_calls" if has_calls => FinishReason::ToolCalls,
        "length" => FinishReason::OutputLimit,
        "content_filter" => FinishReason::Refusal,
        _ => FinishReason::Incomplete,
    };
    if claimed_tool_calls && !has_calls {
        return Err(vec![provider_error(
            ErrorCategory::Protocol,
            "provider claimed tool calls without items",
        )]);
    }
    Ok(ProviderEvent::TurnFinished(TurnFinished::new(
        finish,
        Usage::new(input, output, UsageFinality::Final).with_cache(cache_read, cache_write),
        None,
    )))
}
/// De-chunks a body when the response head declares chunked framing;
/// otherwise returns the body unchanged.
pub(super) fn decode_body(head: &str, body: &[u8]) -> Vec<u8> {
    if !head.to_ascii_lowercase().contains("chunked") {
        return body.to_vec();
    }
    dechunk(body).unwrap_or_else(|| body.to_vec())
}
/// Byte-level `Transfer-Encoding: chunked` decoder. Returns `None` on any
/// framing violation.
pub(super) fn dechunk(body: &[u8]) -> Option<Vec<u8>> {
    dechunk_bounded(body, MAX_RESPONSE_BYTES)
}
pub(super) fn dechunk_bounded(body: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len());
    let mut cursor = 0;
    loop {
        let line_end = find_crlf(body, cursor)?;
        let size_text = std::str::from_utf8(&body[cursor..line_end]).ok()?;
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).ok()?;
        cursor = line_end + 2;
        if size == 0 {
            return Some(out);
        }
        if out.len().saturating_add(size) > max_bytes {
            return None;
        }
        let end = cursor.checked_add(size)?;
        if end > body.len() {
            return None;
        }
        out.extend_from_slice(&body[cursor..end]);
        cursor = end.checked_add(2)?;
        if body.get(cursor - 2..cursor) != Some(b"\r\n") {
            return None;
        }
    }
}
/// Finds the next `\r\n` at or after `from`.
pub(super) fn find_crlf(body: &[u8], from: usize) -> Option<usize> {
    (from..body.len().saturating_sub(1))
        .find(|&index| body[index] == b'\r' && body[index + 1] == b'\n')
}
/// Drains one complete `\n`-terminated line (without the terminator),
/// leaving any partial tail buffered.
pub(super) fn take_line(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let position = buf.iter().position(|&byte| byte == b'\n')?;
    let mut line: Vec<u8> = buf.drain(..=position).collect();
    line.pop();
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Some(line)
}
