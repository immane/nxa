use super::*;

#[test]
fn all_protocols_encode_instructions_without_changing_conversation() {
    for (protocol, response) in [
        (nxa_config::ProtocolKind::ChatCompletions, stop_body("done")),
        (
            nxa_config::ProtocolKind::OpenAiResponses,
            r#"{"id":"resp_1","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}"#.to_owned(),
        ),
        (
            nxa_config::ProtocolKind::AnthropicMessages,
            r#"{"type":"message","content":[{"type":"text","text":"done"}],"stop_reason":"end_turn"}"#.to_owned(),
        ),
    ] {
        for instruction_parts in [
            None,
            Some(("", "")),
            Some(("Agent fixture: \"quoted\"\nUnicode: 日本語", "")),
            Some(("", "Environment fixture: /workspace/project")),
            Some(("Agent fixture", "Environment fixture\nsecond line")),
        ] {
            let (base, served) = serve(200, &response, Duration::ZERO);
            let adapter = OpenAiProvider::new_for_protocol(
                &base,
                present_credential(),
                "test-model",
                protocol,
            )
            .expect("adapter builds");
            let mut request = base_request()
                .with_conversation(vec![
                    ModelContextItem::user_text("fixture prompt").expect("user text builds"),
                ])
                .expect("conversation attaches");
            if let Some((agent, environment)) = instruction_parts {
                request = request
                    .with_instructions(
                        ModelInstructions::new(agent, environment).expect("instructions build"),
                    )
                    .expect("instructions attach");
            }
            request = request
                .with_context_note("Earlier completed exchanges were omitted.")
                .expect("runtime note attaches");
            let rendered = request
                .rendered_instructions()
                .expect("note renders in native instruction field");
            let events = adapter.stream(&request, &live_context());
            assert_eq!(finished(&events).reason(), FinishReason::Stop);
            let raw = served.request.lock().expect("request captured");
            let raw = String::from_utf8_lossy(&raw);
            let (_, body) = raw.split_once("\r\n\r\n").expect("HTTP body exists");
            let body: Value = serde_json::from_str(body).expect("request body is JSON");
            match protocol {
                nxa_config::ProtocolKind::ChatCompletions => {
                    let mut expected = Vec::new();
                    expected.push(serde_json::json!({"role":"system","content":rendered}));
                    expected.push(serde_json::json!({"role":"user","content":"fixture prompt"}));
                    assert_eq!(body["messages"], Value::Array(expected));
                    assert!(body.get("instructions").is_none());
                    assert!(body.get("system").is_none());
                }
                nxa_config::ProtocolKind::OpenAiResponses => {
                    assert_eq!(
                        body["input"],
                        serde_json::json!([{"role":"user","content":"fixture prompt"}])
                    );
                    assert_eq!(
                        body.get("instructions"),
                        Some(Value::String(rendered)).as_ref()
                    );
                    assert!(body.get("system").is_none());
                    assert!(body.get("messages").is_none());
                }
                nxa_config::ProtocolKind::AnthropicMessages => {
                    assert_eq!(
                        body["messages"],
                        serde_json::json!([{"role":"user","content":[{"type":"text","text":"fixture prompt"}]}])
                    );
                    assert_eq!(
                        body.get("system"),
                        Some(Value::String(rendered)).as_ref()
                    );
                    assert!(body.get("instructions").is_none());
                }
            }
        }
    }
}
#[test]
fn all_protocols_reject_unconsumed_opaque_continuation_state() {
    for protocol in [
        nxa_config::ProtocolKind::ChatCompletions,
        nxa_config::ProtocolKind::OpenAiResponses,
        nxa_config::ProtocolKind::AnthropicMessages,
    ] {
        let adapter = OpenAiProvider::new_for_protocol(
            "http://127.0.0.1:1",
            present_credential(),
            "model",
            protocol,
        )
        .expect("adapter builds without connecting");
        let continuation = ContinuationData::new(
            adapter.adapter_identity(),
            "profile",
            b"opaque provider state".to_vec(),
        )
        .expect("continuation is bounded");
        let request = ModelRequest::new(
            RunId::new("run-continuation").expect("run id is valid"),
            TurnId::new("turn-continuation").expect("turn id is valid"),
            "profile",
            Vec::new(),
            Some(continuation),
            1024,
        )
        .expect("request with continuation builds");
        let events = adapter.stream(&request, &live_context());
        assert!(matches!(
            events.first(),
            Some(ProviderEvent::Failed(error))
                if error.category() == ErrorCategory::UnsupportedCapability
        ));
    }
}
#[test]
fn tool_calls_map_to_candidates_with_exact_refs_and_arguments() {
    let body = r#"{"id":"x","choices":[{"message":{"role":"assistant","content":"","tool_calls":[{"id":"call-9","type":"function","function":{"name":"host_read","arguments":"{\"path\":\"src\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":5,"completion_tokens":7}}"#;
    let (base, _) = serve(200, body, Duration::ZERO);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert!(
        !events.iter().any(|event| matches!(
            event,
            ProviderEvent::TextDelta { text, .. } if !text.is_empty()
        )),
        "empty content emits no text delta"
    );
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
    let terminal = finished(&events);
    assert_eq!(terminal.reason(), FinishReason::ToolCalls);
    assert_eq!(
        terminal.usage(),
        Usage::new(Some(5), Some(7), UsageFinality::Final)
    );
}
#[test]
fn requests_carry_model_messages_tools_and_credentials() {
    let (base, served) = serve(200, &stop_body("ok"), Duration::ZERO);
    let call = ToolCall::new(
        RunId::new("run-1").expect("valid"),
        TurnId::new("turn-1").expect("valid"),
        CallId::new("call-1").expect("valid"),
        ToolId::new("host_read", M0_REVISION).expect("valid"),
        NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid"),
    );
    let outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownNotApplied,
        Evidence::HostObserved,
        "out",
        false,
    )
    .expect("outcome builds");
    let request = base_request()
        .with_conversation(vec![
            ModelContextItem::user_text("do it").expect("valid"),
            ModelContextItem::assistant_call("item-9", "prov-9", call).expect("valid"),
            ModelContextItem::tool_result(
                CallId::new("call-1").expect("valid"),
                "item-9",
                "prov-9",
                ToolId::new("host_read", M0_REVISION).expect("valid"),
                outcome,
            )
            .expect("valid"),
        ])
        .expect("conversation attaches")
        .with_tool_definitions(vec![
            ToolSpec::new(
                ToolId::new("host_read", M0_REVISION).expect("valid"),
                "Read a file",
                r#"{"type":"object"}"#,
            )
            .expect("spec builds"),
        ])
        .expect("definitions attach");
    let events = provider(&base).stream(&request, &live_context());
    assert_eq!(finished(&events).reason(), FinishReason::Stop);
    let raw = served.request.lock().expect("request readable").clone();
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").expect("framed request");
    assert!(head.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert!(head.contains("authorization: Bearer "));
    let payload: serde_json::Value = serde_json::from_str(body).expect("JSON body");
    assert_eq!(payload["model"], "test-model");
    assert_eq!(payload["stream"], true);
    assert_eq!(payload["stream_options"]["include_usage"], true);
    assert_eq!(payload["max_tokens"], 1024);
    let messages = payload["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "do it");
    assert_eq!(messages[1]["tool_calls"][0]["id"], "prov-9");
    assert_eq!(
        messages[1]["tool_calls"][0]["function"]["arguments"],
        r#"{"path":"src"}"#
    );
    assert_eq!(messages[2]["role"], "tool");
    assert_eq!(messages[2]["tool_call_id"], "prov-9");
    assert_eq!(messages[2]["content"], "out");
    let tools = payload["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["function"]["name"], "host_read");
}
#[test]
fn malformed_tool_calls_report_which_shape_failed() {
    for (body, category, message) in [
        (
            r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"type":"function","function":{"name":"host_read","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#,
            ErrorCategory::InvalidInput,
            "provider reply tool call is missing an id",
        ),
        (
            r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"c","type":"function"}]},"finish_reason":"tool_calls"}]}"#,
            ErrorCategory::InvalidInput,
            "provider reply tool call is missing a function",
        ),
        (
            r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#,
            ErrorCategory::InvalidInput,
            "provider reply tool call name is invalid",
        ),
        (
            r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"name":"host_read","arguments":{"path":"src"}}}]},"finish_reason":"tool_calls"}]}"#,
            ErrorCategory::InvalidInput,
            "provider reply tool call arguments are invalid",
        ),
        (
            r#"{"choices":[{"message":{"role":"assistant","tool_calls":{"id":"c"}},"finish_reason":"tool_calls"}]}"#,
            ErrorCategory::InvalidInput,
            "provider reply tool calls are invalid",
        ),
    ] {
        let (base, _) = serve(200, body, Duration::ZERO);
        let (actual_category, actual_message) =
            failed_message(provider(&base).stream(&base_request(), &live_context()));
        assert_eq!(actual_category, category, "{body}");
        assert_eq!(actual_message, message, "{body}");
        assert!(
            !actual_message.contains("host_read") && !actual_message.contains("src"),
            "diagnostics never echo vendor values: {actual_message}"
        );
    }
}
#[test]
fn malformed_conversation_pairing_is_rejected_before_network_io() {
    let call = ToolCall::new(
        RunId::new("run-1").unwrap(),
        TurnId::new("turn-1").unwrap(),
        CallId::new("call-1").unwrap(),
        ToolId::new("host_read", M0_REVISION).unwrap(),
        NormalizedArgs::new("{}").unwrap(),
    );
    let assistant = ModelContextItem::assistant_call("item-1", "prov-1", call).unwrap();
    let result = result_for("call-1", "item-1", "prov-1");
    for conversation in [
        vec![assistant.clone()],
        vec![result.clone(), assistant.clone()],
        vec![
            assistant.clone(),
            ModelContextItem::user_text("interrupt").unwrap(),
            result.clone(),
        ],
        vec![
            assistant.clone(),
            result_for("different", "item-1", "prov-1"),
        ],
        vec![
            assistant.clone(),
            result_for("call-1", "different", "prov-1"),
        ],
        vec![
            assistant.clone(),
            result_for("call-1", "item-1", "different"),
        ],
        vec![assistant.clone(), result.clone(), result.clone()],
        vec![assistant.clone(), assistant.clone(), result.clone()],
    ] {
        let request = base_request().with_conversation(conversation).unwrap();
        let (category, message) =
            failed_message(provider("http://127.0.0.1:9/v1").stream(&request, &live_context()));
        assert_eq!(category, ErrorCategory::Protocol);
        assert_eq!(
            message,
            "model conversation has invalid tool response ordering"
        );
    }
}
