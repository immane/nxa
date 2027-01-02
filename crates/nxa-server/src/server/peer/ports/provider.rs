use super::*;

pub(super) fn encode_model_request(request: &ModelRequest) -> Value {
    let mut payload = json!({
        "run": request.run().as_str(),
        "turn": request.turn().as_str(),
        "session": request.session().map(|session| session.as_str()),
        "profile": request.profile(),
        "output_budget_bytes": request.output_budget_bytes() as u64,
        "max_output_tokens": request.max_output_tokens(),
        "reasoning_effort": request.reasoning_effort().map(|effort| effort.as_str()),
        "instructions": {
            "agent": request.instructions().agent(),
            "environment": request.instructions().environment(),
        },
        "context_note": request.context_note(),
    });
    // Move pre-encoded subtrees into the payload instead of serializing them again.
    payload["enabled_tools"] = request.enabled_tools().iter().map(encode_tool_id).collect();
    payload["tool_definitions"] = request
        .tool_definitions()
        .iter()
        .map(|spec| {
            json!({
                "name": spec.id().name(),
                "revision": spec.id().revision(),
                "description": spec.description(),
                "schema": spec.input_schema_json(),
            })
        })
        .collect();
    payload["conversation"] = request
        .conversation()
        .iter()
        .map(encode_context_item)
        .collect();
    payload["continuation"] = request
        .continuation()
        .map_or(Value::Null, encode_continuation);
    payload
}
pub(super) fn encode_context_item(item: &ModelContextItem) -> Value {
    match item {
        ModelContextItem::UserText(text) => {
            json!({"type": "user_text", "text": text.as_str()})
        }
        ModelContextItem::UserImage { text, images } => {
            let mut item = json!({
                "type": "user_image",
                "text": text.as_ref().map(|text| text.as_str()),
            });
            item["images"] = images
                .iter()
                .map(|image| json!({"mime": image.mime(), "base64": image.base64()}))
                .collect();
            item
        }
        ModelContextItem::ChildCompletion(result) => {
            json!({
                "type": "child_completion",
                "parent": result.parent().as_str(),
                "job": result.job().as_str(),
                "status": result.status().as_str(),
                "text": result.text(),
                "truncated": result.truncated(),
                "follow_up": result.is_follow_up(),
                "usage": result.usage().map(encode_usage),
            })
        }
        ModelContextItem::AssistantText {
            item_key,
            text,
            reasoning,
        } => {
            json!({
                "type": "assistant_text",
                "item_key": item_key.as_str(),
                "text": text.as_str(),
                "reasoning": reasoning,
            })
        }
        ModelContextItem::AssistantCall {
            item_key,
            provider_ref,
            call,
            reasoning,
        } => {
            json!({
                "type": "assistant_call",
                "item_key": item_key.as_str(),
                "provider_ref": provider_ref.as_str(),
                "call": encode_tool_call(call),
                "reasoning": reasoning,
            })
        }
        ModelContextItem::AssistantDeniedCall {
            call,
            candidate,
            reasoning,
        } => {
            json!({
                "type": "assistant_denied_call",
                "call": call.as_str(),
                "candidate": {
                    "item_key": candidate.item_key(),
                    "provider_ref": candidate.provider_ref(),
                    "tool": candidate.tool_name(),
                    "arguments_json": candidate.arguments_json(),
                },
                "reasoning": reasoning,
            })
        }
        ModelContextItem::AssistantReasoning { reasoning } => {
            json!({"type": "assistant_reasoning", "reasoning": reasoning})
        }
        ModelContextItem::ToolResult {
            call,
            item_key,
            provider_ref,
            tool,
            outcome,
        } => {
            json!({
                "type": "tool_result",
                "call": call.as_str(),
                "item_key": item_key.as_str(),
                "provider_ref": provider_ref.as_str(),
                "tool": encode_tool_id(tool),
                "outcome": encode_outcome(outcome),
            })
        }
    }
}
pub(super) fn provider_event_payload_bytes(event: &ProviderEvent) -> usize {
    match event {
        ProviderEvent::TextDelta { item_key, text } => item_key.len().saturating_add(text.len()),
        ProviderEvent::ReasoningDelta { text } => text.len(),
        ProviderEvent::ToolCallDelta { item_key, .. } => item_key.len(),
        ProviderEvent::ToolCallReady(candidate) => candidate
            .item_key()
            .len()
            .saturating_add(candidate.provider_ref().len())
            .saturating_add(candidate.tool_name().len())
            .saturating_add(candidate.arguments_json().len()),
        ProviderEvent::Usage(_) | ProviderEvent::Retrying { .. } => 0,
        ProviderEvent::TurnFinished(finished) => {
            finished.continuation().map_or(0, |continuation| {
                continuation
                    .adapter()
                    .len()
                    .saturating_add(continuation.scope().len())
                    .saturating_add(continuation.bytes().len())
            })
        }
        ProviderEvent::Failed(error) => error.message().len().saturating_add(
            error
                .correlation()
                .iter()
                .fold(0usize, |total, (key, value)| {
                    total.saturating_add(key.len()).saturating_add(value.len())
                }),
        ),
    }
}
pub(super) fn decode_provider_open(value: &Value) -> Result<String, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["stream"], &[]).ok_or_else(invalid)?;
    let stream = string_field(object, "stream")?;
    if !valid_opaque_id(stream) {
        return Err(invalid());
    }
    Ok(stream.to_owned())
}
pub(super) fn parse_provider_pull(value: &Value, stream: &str) -> Result<ProviderPull, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    if object.contains_key("pending") {
        only_allowed_keys(object, &["stream", "pending"], &[]).ok_or_else(invalid)?;
        if string_field(object, "stream")? != stream
            || object.get("pending").and_then(Value::as_bool) != Some(true)
        {
            return Err(invalid());
        }
        return Ok(ProviderPull::Pending);
    }
    only_allowed_keys(object, &["stream", "events", "done"], &[]).ok_or_else(invalid)?;
    if string_field(object, "stream")? != stream {
        return Err(invalid());
    }
    let done = object
        .get("done")
        .and_then(Value::as_bool)
        .ok_or_else(invalid)?;
    let events = object
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if events.len() > MAX_CHUNK_EVENTS {
        return Err(limit_error("peer provider chunk exceeds its event bound"));
    }
    let mut parsed = Vec::with_capacity(events.len());
    for event in events {
        parsed.push(decode_provider_event(event)?);
    }
    Ok(ProviderPull::Chunk {
        events: parsed,
        done,
    })
}
pub(super) fn decode_provider_event(value: &Value) -> Result<ProviderEvent, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    match string_field(object, "type")? {
        "text_delta" => {
            only_allowed_keys(object, &["type", "item_key", "text"], &[]).ok_or_else(invalid)?;
            let item_key = string_field(object, "item_key")?;
            ItemKey::new(item_key).map_err(|_| invalid())?;
            let text = string_field(object, "text")?;
            if text.len() > Limits::M0_TEST_TOOL_OUTPUT_BYTES {
                return Err(limit_error("peer provider event exceeds its byte bound"));
            }
            Ok(ProviderEvent::TextDelta {
                item_key: item_key.to_owned(),
                text: text.to_owned(),
            })
        }
        "reasoning_delta" => {
            only_allowed_keys(object, &["type", "text"], &[]).ok_or_else(invalid)?;
            let text = string_field(object, "text")?;
            if text.len() > Limits::M0_TEST_TOOL_OUTPUT_BYTES {
                return Err(limit_error("peer provider event exceeds its byte bound"));
            }
            Ok(ProviderEvent::ReasoningDelta {
                text: text.to_owned(),
            })
        }
        "tool_call_delta" => {
            only_allowed_keys(object, &["type", "item_key", "assembled_bytes"], &[])
                .ok_or_else(invalid)?;
            let item_key = string_field(object, "item_key")?;
            ItemKey::new(item_key).map_err(|_| invalid())?;
            let assembled = u64_field(object, "assembled_bytes")?;
            if assembled > Limits::MAX_ARG_ASSEMBLY_BYTES as u64 {
                return Err(limit_error("peer provider tool progress exceeds its bound"));
            }
            Ok(ProviderEvent::ToolCallDelta {
                item_key: item_key.to_owned(),
                assembled_bytes: assembled as usize,
            })
        }
        "tool_call_ready" => {
            only_allowed_keys(
                object,
                &[
                    "type",
                    "item_key",
                    "provider_ref",
                    "tool_name",
                    "arguments_json",
                ],
                &[],
            )
            .ok_or_else(invalid)?;
            let candidate = CallCandidate::new(
                string_field(object, "item_key")?,
                string_field(object, "provider_ref")?,
                string_field(object, "tool_name")?,
                string_field(object, "arguments_json")?,
            )
            .map_err(|_| invalid())?;
            Ok(ProviderEvent::ToolCallReady(candidate))
        }
        "usage" => {
            only_allowed_keys(object, &["type", "usage"], &[]).ok_or_else(invalid)?;
            let usage = decode_usage(object.get("usage").ok_or_else(invalid)?)?;
            Ok(ProviderEvent::Usage(usage))
        }
        "retrying" => {
            only_allowed_keys(
                object,
                &[
                    "type",
                    "attempt",
                    "max_attempts",
                    "delay_seconds",
                    "category",
                ],
                &[],
            )
            .ok_or_else(invalid)?;
            let attempt = u32::try_from(u64_field(object, "attempt")?).map_err(|_| invalid())?;
            let max_attempts =
                u32::try_from(u64_field(object, "max_attempts")?).map_err(|_| invalid())?;
            let delay_seconds = u64_field(object, "delay_seconds")?;
            if attempt == 0 || max_attempts < attempt || max_attempts > 64 || delay_seconds > 3_600
            {
                return Err(invalid());
            }
            let category =
                parse_error_category(string_field(object, "category")?).ok_or_else(invalid)?;
            Ok(ProviderEvent::Retrying {
                attempt,
                max_attempts,
                delay_seconds,
                category,
            })
        }
        "turn_finished" => {
            only_allowed_keys(object, &["type", "reason", "usage"], &["continuation"])
                .ok_or_else(invalid)?;
            let reason =
                parse_finish_reason(string_field(object, "reason")?).ok_or_else(invalid)?;
            let usage = decode_usage(object.get("usage").ok_or_else(invalid)?)?;
            let continuation = match object.get("continuation") {
                None | Some(Value::Null) => None,
                Some(value) => Some(decode_continuation(value)?),
            };
            let finished =
                TurnFinished::try_new(reason, usage, continuation).map_err(|_| invalid())?;
            Ok(ProviderEvent::TurnFinished(finished))
        }
        "failed" => {
            only_allowed_keys(object, &["type", "error"], &[]).ok_or_else(invalid)?;
            let error = decode_provider_error(object.get("error").ok_or_else(invalid)?)?;
            Ok(ProviderEvent::Failed(error))
        }
        _ => Err(invalid()),
    }
}
pub(super) fn decode_usage(value: &Value) -> Result<Usage, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(
        object,
        &[
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_write_input_tokens",
            "finality",
        ],
        &[],
    )
    .ok_or_else(invalid)?;
    let finality = match string_field(object, "finality")? {
        "provisional" => UsageFinality::Provisional,
        "final" => UsageFinality::Final,
        _ => return Err(invalid()),
    };
    Ok(Usage::new(
        nullable_u64_field(object, "input_tokens")?,
        nullable_u64_field(object, "output_tokens")?,
        finality,
    )
    .with_cache(
        nullable_u64_field(object, "cache_read_input_tokens")?,
        nullable_u64_field(object, "cache_write_input_tokens")?,
    ))
}
pub(super) fn decode_provider_error(value: &Value) -> Result<AgentError, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["category", "retry", "message"], &[]).ok_or_else(invalid)?;
    let category = parse_error_category(string_field(object, "category")?).ok_or_else(invalid)?;
    let retry = parse_retry_guidance(string_field(object, "retry")?).ok_or_else(invalid)?;
    let message = string_field(object, "message")?;
    AgentError::new(category, message, retry).map_err(|_| invalid())
}
pub(super) fn wait_provider_poll(
    context: &ProviderContext,
    deadline: Instant,
) -> Result<(), AgentError> {
    context.check_active()?;
    wait_poll_deadline(deadline)
}
