use super::*;

#[test]
fn configured_responses_and_messages_protocols_use_their_wire_contracts() {
    for (protocol, path, expected_text, response) in [
        (
            nxa_config::ProtocolKind::OpenAiResponses,
            "/v1/responses",
            "Responses hello",
            r#"{"id":"resp_1","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"Responses hello"}]}],"usage":{"input_tokens":2,"output_tokens":3}}"#,
        ),
        (
            nxa_config::ProtocolKind::AnthropicMessages,
            "/v1/messages",
            "Messages hello",
            r#"{"type":"message","content":[{"type":"text","text":"Messages hello"}],"stop_reason":"end_turn","usage":{"input_tokens":4,"output_tokens":5}}"#,
        ),
    ] {
        let (base, served) = serve(200, response, Duration::ZERO);
        let profile = nxa_config::ProviderProfile::new_with_protocol(
            "fixture-provider",
            "Fixture provider",
            nxa_config::AdapterKind::Direct,
            protocol,
            Some(base),
            present_credential(),
            "fixture-model",
        )
        .expect("protocol profile builds");
        let adapter = OpenAiProvider::from_profile(&profile, "fixture-model")
            .expect("profile selects its protocol adapter");
        assert_eq!(adapter.continuation_scope("profile-a"), "profile-a");
        let expected_identity = match protocol {
            nxa_config::ProtocolKind::ChatCompletions => unreachable!(),
            nxa_config::ProtocolKind::OpenAiResponses => "openai-responses-v1",
            nxa_config::ProtocolKind::AnthropicMessages => "anthropic-messages-v1",
        };
        assert_eq!(adapter.adapter_identity(), expected_identity);
        let request = base_request()
            .with_conversation(vec![
                ModelContextItem::user_text("fixture prompt").expect("user text builds"),
            ])
            .expect("conversation attaches")
            .with_tool_definitions(vec![
                ToolSpec::new(
                    ToolId::new("host_read", M0_REVISION).expect("tool id builds"),
                    "Read a file",
                    r#"{"type":"object"}"#,
                )
                .expect("tool spec builds"),
            ])
            .expect("tool definitions attach");
        let events = adapter.stream(&request, &live_context());
        assert!(matches!(
            events.first(),
            Some(ProviderEvent::TextDelta { text, .. }) if text == expected_text
        ));
        assert!(matches!(
            events.last(),
            Some(ProviderEvent::TurnFinished(_))
        ));
        let request = String::from_utf8_lossy(&served.request.lock().expect("request captured"))
            .to_ascii_lowercase();
        assert!(request.contains(path), "request uses the selected endpoint");
        match protocol {
            nxa_config::ProtocolKind::OpenAiResponses => {
                assert!(request.contains("authorization: bearer "));
                assert!(request.contains("\"type\":\"function\""));
                assert!(
                    request
                        .contains("\"input\":[{\"content\":\"fixture prompt\",\"role\":\"user\"}]")
                );
            }
            nxa_config::ProtocolKind::AnthropicMessages => {
                assert!(request.contains("x-api-key:"));
                assert!(request.contains("anthropic-version: 2023-06-01"));
                assert!(request.contains("\"messages\":[{\"content\":[{\"text\":\"fixture prompt\",\"type\":\"text\"}],\"role\":\"user\"}]"));
                assert!(request.contains("\"input_schema\""));
            }
            nxa_config::ProtocolKind::ChatCompletions => unreachable!(),
        }
    }
}
#[test]
fn all_protocols_use_explicit_output_tokens_or_legacy_byte_fallback() {
    use nxa_config::ProtocolKind;

    for (protocol, response) in [
        (ProtocolKind::ChatCompletions, stop_body("done")),
        (
            ProtocolKind::OpenAiResponses,
            r#"{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}"#.to_owned(),
        ),
        (
            ProtocolKind::AnthropicMessages,
            r#"{"type":"message","content":[{"type":"text","text":"done"}],"stop_reason":"end_turn"}"#.to_owned(),
        ),
    ] {
        for (byte_budget, explicit_tokens, expected_tokens) in [
            (1, None, 1),
            (4, None, 1),
            (5, None, 2),
            (4097, None, 1025),
            (4097, Some(1), 1),
            (4097, Some(321), 321),
            (1, Some(u32::MAX), u32::MAX),
        ] {
            let (base, served) = serve(200, &response, Duration::ZERO);
            let adapter = OpenAiProvider::new_for_protocol(
                &base,
                present_credential(),
                "reasoning-model",
                protocol,
            )
            .expect("protocol adapter builds");
            let mut request = ModelRequest::new(
                RunId::new("run-token-limit").expect("run id builds"),
                TurnId::new("turn-token-limit").expect("turn id builds"),
                "web-test",
                Vec::new(),
                None,
                byte_budget,
            )
            .expect("request builds")
            .with_conversation(vec![
                ModelContextItem::user_text("fixture prompt").expect("user text builds"),
            ])
            .expect("conversation attaches");
            if let Some(tokens) = explicit_tokens {
                request = request
                    .with_max_output_tokens(tokens)
                    .expect("positive output token limit attaches");
            }
            assert_eq!(request.output_budget_bytes(), byte_budget);
            let events = adapter.stream(&request, &live_context());
            assert_eq!(finished(&events).reason(), FinishReason::Stop);
            let raw = served.request.lock().expect("request captured");
            let raw = String::from_utf8_lossy(&raw);
            let (_, body) = raw.split_once("\r\n\r\n").expect("HTTP body exists");
            let body: Value = serde_json::from_str(body).expect("request body is JSON");
            let expected = match protocol {
                ProtocolKind::ChatCompletions => serde_json::json!({
                    "model": "reasoning-model",
                    "messages": [{"role":"user","content":"fixture prompt"}],
                    "stream": true,
                    "stream_options": {"include_usage": true},
                    "max_tokens": expected_tokens,
                }),
                ProtocolKind::OpenAiResponses => serde_json::json!({
                    "model": "reasoning-model",
                    "input": [{"role":"user","content":"fixture prompt"}],
                    "stream": true,
                    "max_output_tokens": expected_tokens,
                }),
                ProtocolKind::AnthropicMessages => serde_json::json!({
                    "model": "reasoning-model",
                    "messages": [{"role":"user","content":[{"type":"text","text":"fixture prompt"}]}],
                    "stream": true,
                    "max_tokens": expected_tokens,
                }),
            };
            assert_eq!(
                body, expected,
                "{protocol:?}, bytes={byte_budget}, tokens={explicit_tokens:?}: no inferred reasoning or unsupported fields"
            );
        }
    }
}
#[test]
fn oversized_replies_fail_resource_limit() {
    let big = "x".repeat(nxa_openai::provider::MAX_RESPONSE_BYTES + 1024);
    let (base, _) = serve(200, &stop_body(&big), Duration::ZERO);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::ResourceLimit);
}
#[test]
fn chunked_sse_wire_overhead_can_exceed_content_budget() {
    let padding_line = format!(":{}\n", "x".repeat(512));
    let padding = padding_line.repeat(18_000);
    assert!(padding.len() > nxa_openai::provider::MAX_RESPONSE_BYTES);
    let data = format!(
        "{padding}data: {{\"choices\":[{{\"delta\":{{\"content\":\"ok\"}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n"
    );
    let body = format!("{:X}\r\n{data}\r\n0\r\n\r\n", data.len());
    let head = "HTTP/1.1 200 Test\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n";
    let (base, _) = serve_raw(head, &body);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert_eq!(finished(&events).reason(), FinishReason::Stop);
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::TextDelta { text, .. } if text == "ok"
    )));
}
#[test]
fn sse_single_record_is_bounded_independently_of_wire_budget() {
    let content = "x".repeat(nxa_openai::provider::MAX_RESPONSE_BYTES + 1);
    let payload = serde_json::json!({
        "choices": [{"delta": {"content": content}, "finish_reason": "stop"}]
    });
    let body = format!("data: {payload}\n\ndata: [DONE]\n");
    let (base, _) = serve_raw(&sse_head(body.len()), &body);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::ResourceLimit);
}
#[test]
fn sse_text_fragments_concatenate_to_one_delta() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hello \"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"there\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2}}\n\ndata: [DONE]\n";
    let (base, served) = serve_raw(&sse_head(body.len()), body);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert_eq!(served.hits.load(Ordering::SeqCst), 1);
    assert!(matches!(
        &events[0],
        ProviderEvent::TextDelta { item_key, text }
        if item_key == "item-0" && text == "hello there"
    ));
    let terminal = finished(&events);
    assert_eq!(terminal.reason(), FinishReason::Stop);
    assert_eq!(
        terminal.usage(),
        Usage::new(Some(4), Some(2), UsageFinality::Final)
    );
}
#[test]
fn sse_tool_fragments_assemble_per_index_before_admission() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-9\",\"function\":{\"name\":\"host_read\",\"arguments\":\"{\\\"path\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\":\\\"src\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n",
    );
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let events = provider(&base).stream(&base_request(), &live_context());
    let ready: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ToolCallReady(candidate) => Some(candidate),
            _ => None,
        })
        .collect();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].item_key(), "item-1");
    assert_eq!(ready[0].provider_ref(), "call-9");
    assert_eq!(finished(&events).reason(), FinishReason::ToolCalls);
}
#[test]
fn sse_identity_budget_counts_all_new_indices_in_one_record() {
    let calls: Vec<_> = (0..17)
        .map(|index| {
            serde_json::json!({
                "index": index,
                "id": format!("call-{index}"),
                "function": {"name": "host_read", "arguments": "{}"}
            })
        })
        .collect();
    let record = serde_json::json!({
        "choices": [{"delta": {"tool_calls": calls}, "finish_reason": "tool_calls"}]
    });
    let body = format!("data: {record}\n\ndata: [DONE]\n");
    let (base, _) = serve_raw(&sse_head(body.len()), &body);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::ResourceLimit);
}
#[test]
fn chunked_sse_streams_parse_after_dechunking() {
    let inner = "data: {\"choices\":[{\"delta\":{\"content\":\"ab\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"cd\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n";
    let framed = format!(
        "{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        24,
        &inner[..24],
        inner.len() - 24,
        &inner[24..]
    );
    let head = "HTTP/1.1 200 Test\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n"
        .to_owned();
    let (base, _) = serve_raw(&head, &framed);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert!(matches!(
        &events[0],
        ProviderEvent::TextDelta { item_key, text }
        if item_key == "item-0" && text == "abcd"
    ));
    assert_eq!(finished(&events).reason(), FinishReason::Stop);
}
#[test]
fn incremental_sink_sees_fragments_as_chunks_arrive() {
    use std::sync::Mutex;
    // One SSE line split across TCP segments: the live parser must still
    // emit the fragment once the line completes, not only at EOF.
    let full = "data: {\"choices\":[{\"delta\":{\"content\":\"abcdef\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n";
    let head = sse_head(full.len());
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("loopback binds");
    let port = listener.local_addr().expect("port known").port();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        use std::io::{Read, Write};
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
        let mut head_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !head_buf.ends_with(b"\r\n\r\n") {
            match stream.read_exact(&mut byte) {
                Ok(()) => head_buf.push(byte[0]),
                Err(_) => break,
            }
            if head_buf.len() > 65_536 {
                break;
            }
        }
        let _ = stream.write_all(head.as_bytes());
        let raw = full.as_bytes();
        let _ = stream.write_all(&raw[..20]);
        std::thread::sleep(Duration::from_millis(50));
        let _ = stream.write_all(&raw[20..]);
    });
    let seen = Mutex::new(Vec::new());
    let sink = |event: ProviderEvent| {
        seen.lock().expect("sink log writable").push(event);
    };
    let provider = OpenAiProvider::new(
        &format!("http://127.0.0.1:{port}/v1"),
        present_credential(),
        "m",
    )
    .expect("provider builds");
    let batch = provider.stream_with_sink(&base_request(), &live_context(), &sink);
    let seen = seen.lock().expect("sink log readable").clone();
    assert!(
        seen.iter().any(|event| matches!(
            event,
            ProviderEvent::TextDelta { text, .. } if text == "abcdef"
        )),
        "split lines still stream: {seen:?}"
    );
    assert_eq!(finished(&batch).reason(), FinishReason::Stop);
}
#[test]
fn oversized_write_reports_the_argument_limit_not_an_identity_error() {
    let arguments = "x".repeat(nxa_core::Limits::MAX_ARG_ASSEMBLY_BYTES + 1);
    let body = format!(
        r#"{{"choices":[{{"message":{{"role":"assistant","tool_calls":[{{"id":"c","type":"function","function":{{"name":"host_write","arguments":"{arguments}"}}}}]}},"finish_reason":"tool_calls"}}]}}"#
    );
    let (base, _) = serve(200, &body, Duration::ZERO);
    let (category, message) =
        failed_message(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(category, ErrorCategory::ResourceLimit);
    assert!(message.contains("1 MiB"));
}
#[test]
fn sse_idless_fragments_report_the_missing_id() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"host_read\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n",
    );
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let (category, message) =
        failed_message(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(category, ErrorCategory::Protocol);
    assert_eq!(message, "provider reply tool call is missing an id");
}
#[test]
fn sse_rejects_choice_payload_after_finish_and_unindexed_tool_fragments() {
    for body in [
        concat!(
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\ndata: [DONE]\n"
        ),
        concat!(
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"late\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n"
        ),
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"c\",\"function\":{\"name\":\"host_read\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n",
    ] {
        let (base, _) = serve_raw(&sse_head(body.len()), body);
        assert_eq!(
            failed(provider(&base).stream(&base_request(), &live_context())).0,
            ErrorCategory::Protocol
        );
    }
}
