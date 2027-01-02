use super::*;

#[test]
fn responses_and_messages_reject_reasoning_they_cannot_replay_faithfully() {
    for protocol in [
        nxa_config::ProtocolKind::OpenAiResponses,
        nxa_config::ProtocolKind::AnthropicMessages,
    ] {
        let adapter = OpenAiProvider::new_for_protocol(
            "http://127.0.0.1:1",
            present_credential(),
            "model",
            protocol,
        )
        .expect("protocol adapter builds without connecting");
        let request = base_request()
            .with_conversation(vec![
                ModelContextItem::assistant_reasoning("private reasoning".to_owned())
                    .expect("reasoning fits the context bound"),
            ])
            .expect("reasoning transcript attaches");
        assert!(matches!(
            adapter.stream(&request, &live_context()).first(),
            Some(ProviderEvent::Failed(error))
                if error.category() == ErrorCategory::UnsupportedCapability
        ));
    }
}
#[test]
fn responses_and_messages_reject_unreplayable_reasoning_in_replies() {
    for (protocol, body) in [
        (
            nxa_config::ProtocolKind::OpenAiResponses,
            r#"{"status":"completed","output":[{"type":"reasoning","summary":[]},{"type":"message","content":[{"type":"output_text","text":"answer"}]}]}"#,
        ),
        (
            nxa_config::ProtocolKind::AnthropicMessages,
            r#"{"type":"message","content":[{"type":"thinking","thinking":"hidden trace","signature":"sig"}],"stop_reason":"end_turn"}"#,
        ),
    ] {
        let (base, _) = serve(200, body, Duration::ZERO);
        let adapter =
            OpenAiProvider::new_for_protocol(&base, present_credential(), "model", protocol)
                .expect("protocol adapter builds");
        assert!(matches!(
            adapter.stream(&base_request(), &live_context()).first(),
            Some(ProviderEvent::Failed(error))
                if error.category() == ErrorCategory::UnsupportedCapability
        ));
    }
}
#[test]
fn responses_encrypted_reasoning_never_exposes_tool_candidates_without_replay() {
    let reply = r#"{"status":"completed","output":[{"id":"reasoning-1","type":"reasoning","status":"completed","encrypted_content":"synthetic-opaque-data","summary":[]},{"type":"function_call","call_id":"call-1","name":"host_read","arguments":"{}"}]}"#;
    let sse = concat!(
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"reasoning-1\",\"type\":\"reasoning\",\"status\":\"in_progress\",\"summary\":[]}}\n\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"reasoning-1\",\"type\":\"reasoning\",\"status\":\"completed\",\"encrypted_content\":\"synthetic-opaque-data\",\"summary\":[]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"id\":\"reasoning-1\",\"type\":\"reasoning\",\"status\":\"completed\",\"encrypted_content\":\"synthetic-opaque-data\",\"summary\":[]},{\"type\":\"function_call\",\"call_id\":\"call-1\",\"name\":\"host_read\",\"arguments\":\"{}\"}]}}\n\n"
    );
    for (streaming, body) in [(false, reply), (true, sse)] {
        let (base, _) = if streaming {
            serve_raw(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                body,
            )
        } else {
            serve(200, body, Duration::ZERO)
        };
        let adapter = OpenAiProvider::new_for_protocol(
            &base,
            present_credential(),
            "model",
            nxa_config::ProtocolKind::OpenAiResponses,
        )
        .expect("Responses adapter builds");
        let events = adapter.stream(&base_request(), &live_context());
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::UnsupportedCapability
        ));
    }
}
#[test]
fn responses_and_messages_sse_reject_unreplayable_reasoning() {
    for (protocol, body) in [
        (
            nxa_config::ProtocolKind::OpenAiResponses,
            "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"private\"}\n\n",
        ),
        (
            nxa_config::ProtocolKind::AnthropicMessages,
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"private\",\"signature\":\"sig\"}}\n\n",
        ),
    ] {
        let (base, _) = serve_raw(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            body,
        );
        let adapter =
            OpenAiProvider::new_for_protocol(&base, present_credential(), "model", protocol)
                .expect("protocol adapter builds");
        assert!(matches!(
            adapter.stream(&base_request(), &live_context()).first(),
            Some(ProviderEvent::Failed(error))
                if error.category() == ErrorCategory::UnsupportedCapability
        ));
    }
}
#[test]
fn messages_rejects_redacted_thinking_in_json_and_sse() {
    let block = r#"{"type":"redacted_thinking","data":"opaque"}"#;
    for sse in [false, true] {
        let (base, _) = if sse {
            serve_raw(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                &format!(
                    "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{block}}}\n\n"
                ),
            )
        } else {
            serve(
                200,
                &format!(
                    "{{\"type\":\"message\",\"content\":[{block}],\"stop_reason\":\"end_turn\"}}"
                ),
                Duration::ZERO,
            )
        };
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
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::UnsupportedCapability
        ));
    }
}
#[test]
fn sse_reasoning_fragments_accumulate_in_authoritative_batch() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think \",\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"again\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\n",
        "data: [DONE]\n",
    );
    let (base, _) = serve_raw(&sse_head(body.len()), body);
    let events = provider(&base).stream(&base_request(), &live_context());
    let reasoning: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ReasoningDelta { text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning, vec!["think again".to_owned()]);
    assert_eq!(finished(&events).reason(), FinishReason::Stop);
}
#[test]
fn json_reasoning_content_maps_to_a_reasoning_event() {
    let body = r#"{"choices":[{"message":{"role":"assistant","content":"hi","reasoning_content":"because"},"finish_reason":"stop"}]}"#;
    let (base, _) = serve(200, body, Duration::ZERO);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert!(
        events.iter().any(|event| matches!(
            event,
            ProviderEvent::ReasoningDelta { text } if text == "because"
        )),
        "reasoning is recorded: {events:?}"
    );
    assert_eq!(finished(&events).reason(), FinishReason::Stop);
}
#[test]
fn request_echoes_recorded_reasoning_on_assistant_messages() {
    use nxa_core::{CallId, M0_REVISION, ModelContextItem, ToolId};
    let call = nxa_core::ToolCall::new(
        RunId::new("run-1").expect("valid"),
        nxa_core::TurnId::new("turn-1").expect("valid"),
        CallId::new("call-1").expect("valid"),
        ToolId::new("host_read", M0_REVISION).expect("valid"),
        nxa_core::NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid args build"),
    );
    let request = base_request()
        .with_conversation(vec![
            ModelContextItem::assistant_text_with_reasoning(
                "item-0",
                "reading",
                Some("trace-a".to_owned()),
            )
            .expect("text builds"),
            ModelContextItem::assistant_call_with_reasoning(
                "item-1",
                "prov-9",
                call,
                Some("trace-a".to_owned()),
            )
            .expect("call builds"),
            result_for("call-1", "item-1", "prov-9"),
        ])
        .expect("conversation attaches");
    let (base, served) = serve(200, &stop_body("x"), Duration::ZERO);
    let _ = provider(&base).stream(&request, &live_context());
    let raw = served.request.lock().expect("request readable").clone();
    let text = String::from_utf8_lossy(&raw);
    let (_, body) = text.split_once("\r\n\r\n").expect("framed request");
    let payload: serde_json::Value = serde_json::from_str(body).expect("JSON body");
    let messages = payload["messages"].as_array().expect("messages");
    // One turn's text plus its call merge into a single assistant message.
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["reasoning_content"], "trace-a");
    assert_eq!(messages[0]["content"], "reading");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "prov-9");
}
