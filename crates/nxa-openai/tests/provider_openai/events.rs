use super::*;

#[test]
fn construction_accepts_https_with_verified_tls_bridge() {
    let plain = OpenAiProvider::new("http://h/v1", present_credential(), "m").expect("http builds");
    assert!(!plain.uses_tls());
    let tls = OpenAiProvider::new("https://api.example.com/v1", present_credential(), "m")
        .expect("https builds");
    assert!(tls.uses_tls());
    // Explicit ports still parse on both schemes.
    assert!(
        OpenAiProvider::new("https://h:8443/v1", present_credential(), "m")
            .expect("explicit TLS port builds")
            .uses_tls()
    );
    assert!(
        !OpenAiProvider::new("http://h:11434/v1", present_credential(), "m")
            .expect("explicit plain port builds")
            .uses_tls()
    );
}
#[test]
fn construction_rejects_bad_endpoints_models_and_profiles() {
    for bad in [
        "wss://api.example.com",
        "ftp://api.example.com/v1",
        "api.example.com/v1",
        "",
        "http:///v1",
        "https:///v1",
        "http://h:abc/v1",
        "https://h:abc/v1",
    ] {
        assert!(
            OpenAiProvider::new(bad, present_credential(), "m").is_err(),
            "{bad:?} rejected"
        );
    }
    assert!(OpenAiProvider::new("http://h/v1", present_credential(), "").is_err());
    assert!(OpenAiProvider::new("http://h/v1", present_credential(), "m".repeat(129)).is_err());
    assert!(OpenAiProvider::new("http://h:1/v1", present_credential(), "m").is_ok());
    assert!(OpenAiProvider::new("http://h/v1/", present_credential(), "m").is_ok());

    let mut profile = ProviderProfile::new(
        "acme",
        "Acme",
        AdapterKind::Direct,
        Some("http://localhost:11434/v1".to_owned()),
        present_credential(),
        "default-model",
    )
    .expect("profile builds");
    assert!(OpenAiProvider::from_profile(&profile, "chosen").is_ok());
    let relay = ProviderProfile::new(
        "relay",
        "Relay",
        AdapterKind::Relay,
        Some("http://localhost:11434/v1".to_owned()),
        present_credential(),
        "default-model",
    )
    .expect("profile builds");
    assert!(OpenAiProvider::from_profile(&relay, "chosen").is_ok());
    profile.endpoint = None;
    assert!(OpenAiProvider::from_profile(&profile, "chosen").is_err());
    assert!(
        OpenAiProvider::from_profile(
            &ProviderProfile::new(
                "acme",
                "Acme",
                AdapterKind::Direct,
                Some("http://localhost:11434/v1".to_owned()),
                present_credential(),
                "default-model",
            )
            .expect("profile builds"),
            ""
        )
        .is_err()
    );
}
#[test]
fn stop_turn_maps_text_usage_and_terminal() {
    let (base, served) = serve(200, &stop_body("hello there"), Duration::ZERO);
    let events = provider(&base).stream(
        &base_request()
            .with_conversation(vec![ModelContextItem::user_text("hi").expect("valid")])
            .expect("conversation attaches"),
        &live_context(),
    );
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
        Usage::new(Some(10), Some(3), UsageFinality::Final)
    );
}
#[test]
fn finish_reasons_map_honestly_without_fabrication() {
    for (reason, expected) in [
        ("length", FinishReason::OutputLimit),
        ("content_filter", FinishReason::Refusal),
        ("weird-future-reason", FinishReason::Incomplete),
    ] {
        let body = format!(
            r#"{{"choices":[{{"message":{{"role":"assistant","content":"x"}},"finish_reason":{reason:?}}}]}}"#
        );
        let (base, _) = serve(200, &body, Duration::ZERO);
        let events = provider(&base).stream(&base_request(), &live_context());
        assert_eq!(finished(&events).reason(), expected, "{reason}");
    }
    // Claimed tool calls without any parsed item violate the contract.
    let body = r#"{"choices":[{"message":{"role":"assistant"},"finish_reason":"tool_calls"}]}"#;
    let (base, _) = serve(200, body, Duration::ZERO);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::Protocol);
    // Empty tool name is not a valid candidate either.
    let body = r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"name":"","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#;
    let (base, _) = serve(200, body, Duration::ZERO);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::Protocol);
}
#[test]
fn missing_usage_stays_unknown_never_zero() {
    let body =
        r#"{"choices":[{"message":{"role":"assistant","content":"x"},"finish_reason":"stop"}]}"#;
    let (base, _) = serve(200, body, Duration::ZERO);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert_eq!(
        finished(&events).usage(),
        Usage::new(None, None, UsageFinality::Final)
    );
}
#[test]
fn http_failures_map_to_typed_categories() {
    for (status, category) in [
        (400, ErrorCategory::InvalidInput),
        (413, ErrorCategory::InvalidInput),
        (422, ErrorCategory::InvalidInput),
        (431, ErrorCategory::InvalidInput),
    ] {
        let (base, _) = serve(status, r#"{"error":"nope"}"#, Duration::ZERO);
        let error = failed(provider(&base).stream(&base_request(), &live_context()));
        assert_eq!(error.0, category, "{status}");
        assert_eq!(error.1, RetryGuidance::DoNotRetry);
    }
    let (base, _) = serve(200, "not json{{{", Duration::ZERO);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::Protocol);
    let (base, _) = serve(200, r#"{"choices":[]}"#, Duration::ZERO);
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::Protocol);
}
#[test]
fn elapsed_deadlines_fail_without_network_touch() {
    let (base, served) = serve(200, &stop_body("x"), Duration::ZERO);
    let context = ProviderContext::new(Duration::from_secs(60), false, None)
        .with_control(CancellationToken::new(), Instant::now());
    let error = failed(provider(&base).stream(&base_request(), &context));
    assert_eq!(error.0, ErrorCategory::Timeout);
    assert_eq!(served.hits.load(Ordering::SeqCst), 0);
}
#[test]
fn slow_peers_hit_the_run_deadline() {
    let (base, _) = serve(200, &stop_body("x"), Duration::from_secs(30));
    let context = ProviderContext::new(Duration::from_secs(60), false, None).with_control(
        CancellationToken::new(),
        Instant::now() + Duration::from_millis(150),
    );
    let error = failed(provider(&base).stream(&base_request(), &context));
    assert_eq!(error.0, ErrorCategory::Timeout);
}
#[test]
fn https_construction_accepts_explicit_and_default_ports() {
    assert!(
        OpenAiProvider::new("https://h/v1", present_credential(), "m")
            .expect("default TLS port builds")
            .uses_tls()
    );
    assert!(
        OpenAiProvider::new("https://h:8443/v1/", present_credential(), "m")
            .expect("explicit TLS port builds")
            .uses_tls()
    );
}
#[test]
#[cfg(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
fn stalled_native_tls_handshake_retries_on_a_second_connection() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let provider = provider(&format!("https://127.0.0.1:{port}/v1"))
        .with_operational_settings(&nxa_config::ProviderSettings {
            connect_timeout_seconds: 1,
            fallback_call_timeout_seconds: 10,
            retry_backoff_seconds: vec![1],
            ..Default::default()
        })
        .unwrap();
    let retries = Mutex::new(Vec::new());
    // Leave both connections queued and never send any TLS handshake data.
    let events = provider.stream_with_sink(&base_request(), &live_context(), &|event| {
        retries.lock().unwrap().push(event);
    });
    assert!(matches!(
        retries.into_inner().unwrap().as_slice(),
        [ProviderEvent::Retrying {
            attempt: 1,
            max_attempts: 2,
            delay_seconds: 1,
            category: ErrorCategory::Protocol,
        }]
    ));
    let [ProviderEvent::Failed(error)] = events.as_slice() else {
        panic!("expected a terminal connection failure: {events:?}");
    };
    assert_eq!(error.category(), ErrorCategory::Protocol);
    assert_eq!(error.retry(), RetryGuidance::RetryAfterBackoff);
    assert_eq!(error.message(), "provider is unreachable");
    assert!(
        error
            .correlation()
            .iter()
            .any(|(key, value)| key == "phase" && value == "connect")
    );
    let _first = listener.accept().expect("first connection attempted");
    let _second = listener.accept().expect("second connection attempted");
}
#[test]
fn payment_failure_is_terminal_without_another_attempt() {
    let (base, served) = serve(402, r#"{"error":"payment required"}"#, Duration::ZERO);
    let context = live_context().with_control(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let (category, retry) = failed(provider(&base).stream(&base_request(), &context));
    assert_eq!(category, ErrorCategory::PermissionDenied);
    assert_eq!(retry, RetryGuidance::DoNotRetry);
    assert_eq!(
        served.hits.load(Ordering::SeqCst),
        1,
        "a billing refusal cannot be repaired by replaying the request"
    );
}
#[test]
fn consecutive_turn_calls_merge_per_turn_never_across_results() {
    use nxa_core::{CallId, M0_REVISION, ModelContextItem, ToolId};
    fn read_call(call: &str) -> nxa_core::ToolCall {
        nxa_core::ToolCall::new(
            RunId::new("run-1").expect("valid"),
            nxa_core::TurnId::new("turn-1").expect("valid"),
            CallId::new(call).expect("valid"),
            ToolId::new("host_read", M0_REVISION).expect("valid"),
            nxa_core::NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid args build"),
        )
    }
    let request = base_request()
        .with_conversation(vec![
            ModelContextItem::assistant_text("item-0", "first").expect("text builds"),
            ModelContextItem::assistant_call("item-1", "prov-1", read_call("call-1"))
                .expect("call builds"),
            ModelContextItem::assistant_call("item-2", "prov-2", read_call("call-2"))
                .expect("call builds"),
            result_for("call-1", "item-1", "prov-1"),
            result_for("call-2", "item-2", "prov-2"),
        ])
        .expect("conversation attaches");
    let (base, served) = serve(200, &stop_body("x"), Duration::ZERO);
    let _ = provider(&base).stream(&request, &live_context());
    let raw = served.request.lock().expect("request readable").clone();
    let text = String::from_utf8_lossy(&raw);
    let (_, body) = text.split_once("\r\n\r\n").expect("framed request");
    let payload: serde_json::Value = serde_json::from_str(body).expect("JSON body");
    let messages = payload["messages"].as_array().expect("messages");
    // Text plus both calls of one turn: one assistant message, vendor
    // pairing rule satisfied (tool responses follow it directly).
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["content"], "first");
    let calls = messages[0]["tool_calls"].as_array().expect("calls");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["id"], "prov-1");
    assert_eq!(calls[1]["id"], "prov-2");
}
#[test]
fn vendor_rejection_text_is_not_echoed_even_without_secret_markers() {
    let body = r#"{"error":{"message":"messages[3].reasoning_content is required in thinking mode","type":"invalid_request_error"}}"#;
    let (base, _) = serve(400, body, Duration::ZERO);
    let events = provider(&base).stream(&base_request(), &live_context());
    assert_eq!(events.len(), 1, "failures are single events: {events:?}");
    match &events[0] {
        ProviderEvent::Failed(error) => {
            assert_eq!(error.category(), ErrorCategory::InvalidInput);
            assert!(
                error
                    .correlation()
                    .iter()
                    .any(|(key, value)| key == "http_status" && value == "400")
            );
            assert_eq!(error.message(), "provider request was rejected");
        }
        other => panic!("expected a failure, got {other:?}"),
    }
}
#[test]
fn vendor_rejection_without_usable_text_falls_back_to_static() {
    for body in [
        r#"{"error":{"message":"Rejected confidential prompt: customer medical record and /private/client-contract.txt"}}"#,
        r#"{"error":"nope"}"#,
        r#"{"error":{"message":""}}"#,
        r#"{"ok":true}"#,
        "not json at all",
    ] {
        let (base, _) = serve(422, body, Duration::ZERO);
        let events = provider(&base).stream(&base_request(), &live_context());
        assert_eq!(events.len(), 1, "failures are single events: {events:?}");
        match &events[0] {
            ProviderEvent::Failed(error) => {
                assert_eq!(error.category(), ErrorCategory::InvalidInput, "{body}");
                assert_eq!(error.message(), "provider request was rejected", "{body}");
            }
            other => panic!("expected a failure for {body}, got {other:?}"),
        }
    }
}
