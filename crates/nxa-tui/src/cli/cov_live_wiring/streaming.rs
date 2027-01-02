use super::*;

#[test]
fn context_settings_follow_the_pending_model_snapshot() {
    let mut selected = selection_with(Some("m0"));
    selected.config = UserConfig::from_json(
        r#"{
        "revision": 2,
        "providers": [{
            "id": "demo-provider", "display_name": "Demo", "adapter": "direct",
            "protocol": "chat_completions", "endpoint": "https://example.invalid",
            "credential": {"env": "NXA_TUI_TEST_KEY"}, "default_model": "demo-model"
        }],
        "models": [{"id": "m0", "provider": "demo-provider", "name": "demo-model",
            "context_window_tokens": 94208, "context_management": {"target_percent": 5}}],
        "favourites": [], "recent": []
    }"#,
    )
    .unwrap();
    let expected = selected
        .config
        .context_management_for("demo-provider", Some("m0"))
        .unwrap();
    let LiveResolve::Live(adapter) =
        resolve_live_adapter(&selected, |_, _| Ok("secret".to_owned()))
    else {
        panic!("configured adapter must resolve without network I/O");
    };
    assert_eq!(adapter.context_management(), expected);
    let mut latest = selected.clone();
    latest.active_model = None;
    latest.pending_run = Some(Box::new(selected));
    let binding = Arc::new(Mutex::new(latest));
    let provider = PerRunProvider::live(binding.clone());
    assert_eq!(provider.context_management(), expected);
    binding.lock().unwrap().pending_run = None;
    assert_eq!(
        provider.context_management(),
        nxa_core::ContextManagementSettings::default()
    );
}
#[test]
fn live_wrapper_delivers_text_before_the_http_turn_finishes() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("mock binds");
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (observed, wait_observed) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("mock accepts");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        stream.read_exact(&mut vec![0; length]).unwrap();
        stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"early\"},\"finish_reason\":null}]}\n\n").unwrap();
        // Do not finish the response until the wrapper's caller has
        // observed the prefix. A batch-only wrapper cannot satisfy this.
        wait_observed
            .recv_timeout(Duration::from_secs(5))
            .expect("early sink delivery");
        stream.write_all(b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n").unwrap();
    });
    let request = ModelRequest::new(
        RunId::new("run-stream").unwrap(),
        nxa_core::TurnId::new("turn-stream").unwrap(),
        "test-profile",
        Vec::new(),
        None,
        4096,
    )
    .unwrap();
    let wrapper = PerRunProvider::new();
    {
        let mut current = wrapper.current.lock().unwrap();
        current.run = Some(request.run().clone());
        current.provider = ActiveProvider::Live(Box::new(
            OpenAiProvider::new(
                &endpoint,
                nxa_config::CredentialRef::env_var("PATH").unwrap(),
                "test-model",
            )
            .unwrap(),
        ));
    }
    let events = wrapper.stream_with_sink(
        &request,
        &ProviderContext::new(Duration::from_secs(10), false, None),
        &|event| {
            if let ProviderEvent::TextDelta { text, .. } = event {
                assert_eq!(text, "early");
                observed.send(()).unwrap();
            } else {
                assert!(!event.is_terminal());
            }
        },
    );
    assert!(wrapper.supports_incremental_streaming());
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnFinished(_))
    ));
    server.join().expect("mock finishes");
}
#[test]
fn wrapper_forwards_reasoning_policy_and_summary_context_settings() {
    let mut config = UserConfig::from_json(
        r#"{
        "revision": 2,
        "providers": [{
            "id": "p", "display_name": "P", "adapter": "direct",
            "protocol": "chat_completions", "endpoint": "https://example.invalid/v1",
            "credential": {"env": "PATH"}, "default_model": "deepseek-chat"
        }],
        "models": [
            {"id": "task", "provider": "p", "name": "deepseek-chat"},
            {"id": "sum", "provider": "p", "name": "plain-model", "context_window_tokens": 32768}
        ],
        "context_management": {"summary_model": "sum", "summary_max_output_tokens": 1024},
        "favourites": [], "recent": []
    }"#,
    )
    .unwrap();
    let selection = LiveSelection {
        config: config.clone(),
        config_path: None,
        provider_settings: Default::default(),
        active_model: Some("task".into()),
        demo: false,
        pending_run: None,
        pending_run_id: None,
    };
    let provider = PerRunProvider::live(Arc::new(Mutex::new(selection)));
    assert_eq!(
        provider.reasoning_replay_policy(),
        nxa_core::ReasoningReplayPolicy::Required,
        "DeepSeek chat requires echoed reasoning"
    );
    let settings = provider
        .summary_context_management_for_run(&RunId::new("route-policy").unwrap())
        .expect("separate summary settings are forwarded");
    assert_eq!(settings.window.map(|window| window.tokens()), Some(32768));
    assert_eq!(
        provider.summary_max_output_tokens_for_run(&RunId::new("route-policy").unwrap()),
        Some(1024)
    );
    config.set_summary_model(None).unwrap();
    config.set_summary_max_output_tokens(None).unwrap();
    for (protocol, model, expected) in [
        (
            "chat_completions",
            "plain-model",
            nxa_core::ReasoningReplayPolicy::RecentTurns { turns: 2 },
        ),
        (
            "openai_responses",
            "plain-model",
            nxa_core::ReasoningReplayPolicy::Omit,
        ),
        (
            "anthropic_messages",
            "plain-model",
            nxa_core::ReasoningReplayPolicy::Omit,
        ),
    ] {
        let mut document: serde_json::Value = serde_json::from_str(&config.to_json()).unwrap();
        document["providers"][0]["protocol"] = serde_json::json!(protocol);
        document["providers"][0]["default_model"] = serde_json::json!(model);
        document["models"][0]["name"] = serde_json::json!(model);
        let config = UserConfig::from_json(&document.to_string()).unwrap();
        let selection = LiveSelection {
            config,
            config_path: None,
            provider_settings: Default::default(),
            active_model: Some("task".into()),
            demo: false,
            pending_run: None,
            pending_run_id: None,
        };
        let provider = PerRunProvider::live(Arc::new(Mutex::new(selection)));
        assert_eq!(provider.reasoning_replay_policy(), expected, "{protocol}");
    }
}
#[test]
fn failure_events_are_terminal_with_static_diagnostics() {
    for (category, retry) in [
        (ErrorCategory::Authentication, RetryGuidance::SafeToRetry),
        (ErrorCategory::InvalidInput, RetryGuidance::DoNotRetry),
    ] {
        match live_failure(category, "static diagnostic") {
            ProviderEvent::Failed(error) => {
                assert_eq!(error.category(), category);
                assert_eq!(error.retry(), retry);
            }
            _ => panic!("resolution failures are terminal"),
        }
    }
}
