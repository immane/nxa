use super::*;

#[test]
fn capabilities_describe_text_tool_calls_and_streaming() {
    let capabilities = OpenAiProvider::new("http://localhost:11434/v1", present_credential(), "m")
        .expect("provider builds")
        .capabilities();
    assert!(capabilities.text);
    assert!(capabilities.tool_calls);
    assert!(capabilities.streaming);
    assert!(capabilities.usage_reporting);
    assert_eq!(capabilities.max_context_items, None);
    assert_eq!(capabilities.max_output_bytes, None);
    assert_eq!(
        OpenAiProvider::new("http://localhost:11434/v1", present_credential(), "m")
            .expect("provider builds")
            .model(),
        "m"
    );
}
#[test]
fn responses_and_messages_sse_normalize_text_tool_calls_and_termination() {
    let responses_body = concat!(
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\"}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"hello\"}]},{\"type\":\"function_call\",\"call_id\":\"call-1\",\"name\":\"host_read\",\"arguments\":\"{\\\"path\\\":\\\"a\\\"}\"}],\"usage\":{\"input_tokens\":2,\"output_tokens\":3}}}\n\n"
    );
    let (base, _) = serve_raw(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
        responses_body,
    );
    let responses = OpenAiProvider::new_for_protocol(
        &base,
        present_credential(),
        "model",
        nxa_config::ProtocolKind::OpenAiResponses,
    )
    .expect("Responses adapter builds");
    let provisional = Mutex::new(Vec::new());
    let events = responses.stream_with_sink(&base_request(), &live_context(), &|event| {
        provisional.lock().expect("sink list writable").push(event)
    });
    assert!(
        matches!(provisional.lock().expect("sink list readable").first(), Some(ProviderEvent::TextDelta { text, .. }) if text == "hello")
    );
    assert!(
        matches!(events.get(1), Some(ProviderEvent::ToolCallReady(candidate)) if candidate.provider_ref() == "call-1")
    );
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnFinished(_))
    ));

    let anthropic_body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":4}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu-1\",\"name\":\"host_read\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"b\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (base, _) = serve_raw(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
        anthropic_body,
    );
    let messages = OpenAiProvider::new_for_protocol(
        &base,
        present_credential(),
        "model",
        nxa_config::ProtocolKind::AnthropicMessages,
    )
    .expect("Messages adapter builds");
    let events = messages.stream(&base_request(), &live_context());
    assert!(
        matches!(events.first(), Some(ProviderEvent::ToolCallReady(candidate)) if candidate.provider_ref() == "toolu-1" && candidate.arguments_json() == "{\"path\":\"b\"}")
    );
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnFinished(_))
    ));
}
#[test]
fn responses_incomplete_tool_proposals_are_never_dispatchable() {
    for (status, body) in [
        (
            "JSON",
            r#"{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"function_call","call_id":"partial-call","name":"host_read","arguments":"{\"path\":\"x\"}"}]}"#,
        ),
        (
            "SSE",
            r#"data: {"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"function_call","call_id":"partial-call","name":"host_read","arguments":"{\"path\":\"x\"}"}]}}"#,
        ),
    ] {
        let (base, _) = if status == "JSON" {
            serve(200, body, Duration::ZERO)
        } else {
            serve_raw(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                &format!("{body}\n\n"),
            )
        };
        let adapter = OpenAiProvider::new_for_protocol(
            &base,
            present_credential(),
            "model",
            nxa_config::ProtocolKind::OpenAiResponses,
        )
        .expect("Responses adapter builds");
        let events = adapter.stream(&base_request(), &live_context());
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ProviderEvent::ToolCallReady(_))),
            "{status} incomplete response exposed a tool call: {events:?}"
        );
        assert!(matches!(
            events.last(),
            Some(ProviderEvent::TurnFinished(finished))
                if finished.reason() == FinishReason::OutputLimit
        ));
    }
}
#[test]
fn messages_sse_rejects_unclosed_or_misordered_content_blocks() {
    for body in [
        concat!(
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu-1\",\"name\":\"host_read\",\"input\":{}}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
        ),
        concat!(
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
        ),
    ] {
        let (base, _) = serve_raw(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            body,
        );
        let adapter = OpenAiProvider::new_for_protocol(
            &base,
            present_credential(),
            "model",
            nxa_config::ProtocolKind::AnthropicMessages,
        )
        .expect("Messages adapter builds");
        assert!(matches!(
            adapter.stream(&base_request(), &live_context()).first(),
            Some(ProviderEvent::Failed(error)) if error.category() == ErrorCategory::Protocol
        ));
    }
}
#[test]
fn messages_sse_rejects_invalid_delta_fields_and_block_types() {
    let tool = serde_json::json!({"type":"tool_use","id":"toolu-1","name":"host_read","input":{}});
    let text = serde_json::json!({"type":"text","text":""});
    for (block, delta) in [
        (tool.clone(), serde_json::json!({"type":"input_json_delta"})),
        (
            tool.clone(),
            serde_json::json!({"type":"input_json_delta","partial_json":42}),
        ),
        (
            tool.clone(),
            serde_json::json!({"type":"input_json_delta","partial_json":null}),
        ),
        (
            tool.clone(),
            serde_json::json!({"type":"text_delta","text":"wrong block"}),
        ),
        (tool.clone(), serde_json::json!({"type":"unknown_delta"})),
        (tool, serde_json::json!({})),
        (
            text.clone(),
            serde_json::json!({"type":"input_json_delta","partial_json":"{}"}),
        ),
        (text.clone(), serde_json::json!({"type":"text_delta"})),
        (text, serde_json::json!({"type":"text_delta","text":42})),
    ] {
        let body = format!(
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{block}}}\n\n\
             data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{delta}}}\n\n\
             data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
             data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}}}}\n\n\
             data: {{\"type\":\"message_stop\"}}\n\n"
        );
        let (base, _) = serve_raw(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            &body,
        );
        let adapter = OpenAiProvider::new_for_protocol(
            &base,
            present_credential(),
            "model",
            nxa_config::ProtocolKind::AnthropicMessages,
        )
        .expect("Messages adapter builds");
        let provisional = Mutex::new(Vec::new());
        let events = adapter.stream_with_sink(&base_request(), &live_context(), &|event| {
            provisional.lock().unwrap().push(event);
        });
        assert!(
            matches!(events.as_slice(), [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Protocol),
            "invalid delta {delta} for block {block} was accepted: {events:?}"
        );
        assert!(provisional.lock().unwrap().is_empty());
    }
}
#[test]
fn messages_sse_pairs_interleaved_arguments_by_sparse_block_index() {
    let body = concat!(
        "data: {\"type\":\"content_block_start\",\"index\":99,\"content_block\":{\"type\":\"tool_use\",\"id\":\"second\",\"name\":\"host_read\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"first\",\"name\":\"host_read\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"a\\\"}\"}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":99,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"b\\\"}\"}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":99}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let adapter = OpenAiProvider::new_for_protocol(
        &base,
        present_credential(),
        "model",
        nxa_config::ProtocolKind::AnthropicMessages,
    )
    .unwrap();
    let events = adapter.stream(&base_request(), &live_context());
    let calls: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ToolCallReady(call) => {
                Some((call.provider_ref(), call.arguments_json()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [("first", r#"{"path":"a"}"#), ("second", r#"{"path":"b"}"#)]
    );
}
#[test]
fn messages_sse_rejects_repeated_starts_stops_and_post_stop_deltas() {
    let start = "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu-1\",\"name\":\"host_read\",\"input\":{}}}\n\n";
    let stop = "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n";
    let delta = "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n\n";
    for prefix in [
        format!("{start}{start}"),
        format!("{start}{stop}{start}"),
        format!("{start}{stop}{stop}"),
        format!("{start}{stop}{delta}"),
        stop.to_owned(),
    ] {
        let body = format!(
            "{prefix}data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}}}}\n\ndata: {{\"type\":\"message_stop\"}}\n\n"
        );
        let (base, _) = serve_raw(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            &body,
        );
        let adapter = OpenAiProvider::new_for_protocol(
            &base,
            present_credential(),
            "model",
            nxa_config::ProtocolKind::AnthropicMessages,
        )
        .expect("Messages adapter builds");
        let events = adapter.stream(&base_request(), &live_context());
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Protocol
        ));
    }
}
#[test]
fn responses_and_messages_replay_tool_calls_with_their_results() {
    let call = ToolCall::new(
        RunId::new("run-1").expect("run id builds"),
        TurnId::new("turn-1").expect("turn id builds"),
        CallId::new("call-1").expect("call id builds"),
        ToolId::new("host_read", M0_REVISION).expect("tool id builds"),
        NormalizedArgs::new(r#"{"path":"src/main.rs"}"#).expect("arguments normalize"),
    );
    let outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownNotApplied,
        Evidence::HostObserved,
        "file contents",
        false,
    )
    .expect("tool outcome builds");
    let conversation = vec![
        ModelContextItem::user_text("read the file").expect("user text builds"),
        ModelContextItem::assistant_call("item-1", "provider-call-1", call)
            .expect("assistant call builds"),
        ModelContextItem::tool_result(
            CallId::new("call-1").expect("call id builds"),
            "item-1",
            "provider-call-1",
            ToolId::new("host_read", M0_REVISION).expect("tool id builds"),
            outcome,
        )
        .expect("tool result builds"),
    ];
    for protocol in [
        nxa_config::ProtocolKind::OpenAiResponses,
        nxa_config::ProtocolKind::AnthropicMessages,
    ] {
        let response = match protocol {
            nxa_config::ProtocolKind::OpenAiResponses => {
                r#"{"id":"resp_2","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}],"usage":{"input_tokens":3,"output_tokens":2}}"#
            }
            nxa_config::ProtocolKind::AnthropicMessages => {
                r#"{"type":"message","content":[{"type":"text","text":"done"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":2}}"#
            }
            nxa_config::ProtocolKind::ChatCompletions => unreachable!(),
        };
        let (base, served) = serve(200, response, Duration::ZERO);
        let adapter =
            OpenAiProvider::new_for_protocol(&base, present_credential(), "model", protocol)
                .expect("protocol adapter builds");
        let request = base_request()
            .with_conversation(conversation.clone())
            .expect("tool transcript attaches")
            .with_tool_definitions(vec![
                ToolSpec::new(
                    ToolId::new("host_read", M0_REVISION).expect("tool id builds"),
                    "Read a file",
                    r#"{"type":"object"}"#,
                )
                .expect("tool spec builds"),
            ])
            .expect("tool definition attaches");
        let events = adapter.stream(&request, &live_context());
        assert!(
            matches!(
                events.first(),
                Some(ProviderEvent::TextDelta { text, .. }) if text == "done"
            ),
            "protocol {protocol:?} response events: {events:?}"
        );
        let captured = served.request.lock().expect("request captured").clone();
        let captured = String::from_utf8_lossy(&captured);
        let (_, body) = captured.split_once("\r\n\r\n").expect("request framed");
        let body: Value = serde_json::from_str(body).expect("request body is JSON");
        match protocol {
            nxa_config::ProtocolKind::OpenAiResponses => {
                assert_eq!(body["input"][1]["type"], "function_call");
                assert_eq!(body["input"][1]["call_id"], "provider-call-1");
                assert_eq!(body["input"][1]["arguments"], r#"{"path":"src/main.rs"}"#);
                assert_eq!(body["input"][2]["type"], "function_call_output");
                assert_eq!(body["input"][2]["call_id"], "provider-call-1");
                assert_eq!(body["input"][2]["output"], "file contents");
            }
            nxa_config::ProtocolKind::AnthropicMessages => {
                assert_eq!(body["messages"][1]["role"], "assistant");
                assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
                assert_eq!(body["messages"][1]["content"][0]["id"], "provider-call-1");
                assert_eq!(
                    body["messages"][1]["content"][0]["input"]["path"],
                    "src/main.rs"
                );
                assert_eq!(body["messages"][2]["role"], "user");
                assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
                assert_eq!(
                    body["messages"][2]["content"][0]["tool_use_id"],
                    "provider-call-1"
                );
                assert_eq!(
                    body["messages"][2]["content"][0]["content"],
                    "file contents"
                );
            }
            nxa_config::ProtocolKind::ChatCompletions => unreachable!(),
        }
    }
}
#[test]
fn responses_and_messages_errors_are_static_and_partial_streams_never_replay() {
    for protocol in [
        nxa_config::ProtocolKind::OpenAiResponses,
        nxa_config::ProtocolKind::AnthropicMessages,
    ] {
        let (base, _) = serve(
            400,
            r#"{"error":"private vendor response containing sensitive text"}"#,
            Duration::ZERO,
        );
        let adapter =
            OpenAiProvider::new_for_protocol(&base, present_credential(), "model", protocol)
                .expect("protocol adapter builds");
        let events = adapter.stream(
            &base_request(),
            &ProviderContext::new(Duration::from_millis(1_500), false, None),
        );
        assert_eq!(failed(events).0, ErrorCategory::InvalidInput);

        let (base, served) = match protocol {
            nxa_config::ProtocolKind::OpenAiResponses => serve_raw(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
            ),
            nxa_config::ProtocolKind::AnthropicMessages => serve_raw(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                concat!(
                    "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n",
                    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
                ),
            ),
            nxa_config::ProtocolKind::ChatCompletions => unreachable!(),
        };
        let adapter =
            OpenAiProvider::new_for_protocol(&base, present_credential(), "model", protocol)
                .expect("protocol adapter builds");
        let context = live_context().with_control(
            CancellationToken::new(),
            Instant::now() + Duration::from_millis(250),
        );
        let events = adapter.stream(&base_request(), &context);
        let (category, retry) = failed(events);
        assert_eq!(category, ErrorCategory::Protocol);
        assert_eq!(retry, RetryGuidance::RetryAfterBackoff);
        assert_eq!(served.hits.load(Ordering::SeqCst), 1);
    }
}
#[test]
fn sse_without_termination_is_a_truncation_not_a_stop() {
    let body =
        "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n";
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::Protocol);
}
#[test]
fn sse_claimed_tool_calls_without_items_still_violates_the_contract() {
    let body =
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n";
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::Protocol);
}
#[test]
fn sse_accepts_code_responses_with_more_than_sixty_five_thousand_records() {
    let mut body = String::new();
    for _ in 0..70_000 {
        body.push_str(
            "data: {\"choices\":[{\"delta\":{\"content\":\"x\"},\"finish_reason\":null}]}\n\n",
        );
    }
    body.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");
    body.push_str("data: [DONE]\n");
    let (base, _) = serve_raw(&sse_head(body.len()), &body);
    let events = provider(&base).stream(&base_request(), &live_context());
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text.len(), 70_000);
    assert_eq!(finished(&events).reason(), FinishReason::Stop);
}
#[test]
fn incremental_sink_streams_text_and_usage_but_withholds_dispatch() {
    use std::sync::Mutex;
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"hello \"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-9\",\"function\":{\"name\":\"host_read\",\"arguments\":\"{\\\"path\\\":\\\"src\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":7}}\n\n",
        "data: [DONE]\n",
    );
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let seen = Mutex::new(Vec::new());
    let sink = |event: ProviderEvent| {
        seen.lock().expect("sink log writable").push(event);
    };
    let batch = provider(&base).stream_with_sink(&base_request(), &live_context(), &sink);
    let seen = seen.lock().expect("sink log readable").clone();
    assert!(
        seen.iter().any(|event| matches!(
            event,
            ProviderEvent::TextDelta { text, .. } if text == "hello "
        )),
        "text fragments stream provisionally: {seen:?}"
    );
    assert!(
        seen.iter().any(|event| matches!(
            event,
            ProviderEvent::Usage(usage) if usage.input_tokens() == Some(5)
        )),
        "usage streams provisionally: {seen:?}"
    );
    assert!(
        !seen.iter().any(|event| matches!(
            event,
            ProviderEvent::ToolCallReady(_) | ProviderEvent::TurnFinished(_)
        )),
        "candidates and terminals never travel the sink: {seen:?}"
    );
    let ready = batch
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ToolCallReady(candidate) => Some(candidate),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(ready.len(), 1, "the batch stays authoritative: {batch:?}");
    assert_eq!(finished(&batch).reason(), FinishReason::ToolCalls);
}
#[test]
fn sse_object_arguments_report_the_field_not_generic_json() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-9\",\"function\":{\"name\":\"host_read\",\"arguments\":{\"path\":\"src\"}}}]},\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n",
    );
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let (category, message) =
        failed_message(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(category, ErrorCategory::Protocol);
    assert_eq!(message, "provider reply tool call arguments are invalid");
}
#[test]
fn http_status_classes_point_in_different_directions() {
    for (status, category, message) in [
        (
            400,
            ErrorCategory::InvalidInput,
            "provider request was rejected",
        ),
        (
            422,
            ErrorCategory::InvalidInput,
            "provider request was rejected",
        ),
    ] {
        let (base, _) = serve(status, r#"{"error":"nope"}"#, Duration::ZERO);
        let events = provider(&base).stream(&base_request(), &live_context());
        assert_eq!(events.len(), 1, "failures are single events: {events:?}");
        match &events[0] {
            ProviderEvent::Failed(error) => {
                assert_eq!(error.category(), category, "{status}");
                assert_eq!(error.message(), message, "{status}");
            }
            other => panic!("expected a failure for {status}, got {other:?}"),
        }
    }
}
#[test]
fn sse_accepts_duplicate_empty_terminal_chunk_with_usage() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"\",\"role\":\"assistant\",\"reasoning\":\"think\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-9\",\"type\":\"function\",\"function\":{\"name\":\"host_read\",\"arguments\":\"{\\\"path\\\":\\\"src\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"\",\"role\":\"assistant\",\"reasoning\":null},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":7}}\n\n",
        "data: [DONE]\n",
    );
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallReady(candidate) if candidate.provider_ref() == "call-9"
    )));
    let terminal = finished(&events);
    assert_eq!(terminal.reason(), FinishReason::ToolCalls);
    assert_eq!(
        terminal.usage(),
        Usage::new(Some(5), Some(7), UsageFinality::Final)
    );
}
