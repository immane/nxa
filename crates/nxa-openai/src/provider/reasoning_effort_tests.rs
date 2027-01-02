use super::OpenAiProvider;
use nxa_config::{AdapterKind, CredentialRef, ProtocolKind, ProviderProfile};
use nxa_core::{ModelContextItem, ModelRequest, ProviderPort, ReasoningEffort, RunId, TurnId};

fn request(with_effort: bool) -> ModelRequest {
    let request = ModelRequest::new(
        RunId::new("reasoning-effort-run").unwrap(),
        TurnId::new("reasoning-effort-turn").unwrap(),
        "summary",
        Vec::new(),
        None,
        8192,
    )
    .unwrap()
    .with_conversation(vec![
        ModelContextItem::user_text("Summarize history").unwrap(),
    ])
    .unwrap();
    if with_effort {
        request.with_reasoning_effort(ReasoningEffort::Low)
    } else {
        request
    }
}

#[test]
fn reasoning_effort_is_sent_to_ollama_but_not_generic_chat_completions() {
    let credential = CredentialRef::env_var("TEST_TOKEN").unwrap();
    let ollama = OpenAiProvider::new(
        "http://ollama:11434/v1",
        credential.clone(),
        "qwen3.8-27b-iq3m-92k:latest",
    )
    .unwrap();
    let body = ollama.request_body(&request(true)).unwrap();
    assert_eq!(body["reasoning_effort"], "low");

    let ordinary = OpenAiProvider::new(
        "http://127.0.0.1:43210/v1",
        credential,
        "generic-compatible-model",
    )
    .unwrap();
    let body = ordinary.request_body(&request(true)).unwrap();
    assert!(body.get("reasoning_effort").is_none());
    let body = ollama.request_body(&request(false)).unwrap();
    assert!(body.get("reasoning_effort").is_none());
}

#[test]
fn go_output_limit_hint_is_scoped_to_the_verified_chat_route() {
    let endpoint = "https://opencode.ai/inference/go/openai/v1";
    let model = "deepseek-v4.1-flash";
    let retry = request(true).with_max_output_tokens(16_384).unwrap();
    for (url, name, supported) in [
        (endpoint, model, true),
        (endpoint, "another-model", false),
        ("https://opencode.ai/v1", model, false),
        ("https://other.example/inference/go/openai/v1", model, false),
    ] {
        let profile = profile(url, ProtocolKind::ChatCompletions);
        let adapter = OpenAiProvider::from_profile(&profile, name).unwrap();
        assert_eq!(adapter.can_reduce_reasoning(retry.run()), supported);
        let regular = adapter.request_body(&request(false)).unwrap();
        assert!(regular.get("reasoning_effort").is_none());
        let body = adapter.request_body(&retry).unwrap();
        assert_eq!(
            body["reasoning_effort"].as_str(),
            supported.then_some("low")
        );
        assert_eq!(body["max_tokens"], 16_384);
        assert!(body.get("thinking").is_none());
        let disabled = request(false).with_reasoning_effort(ReasoningEffort::Disabled);
        assert!(
            adapter
                .request_body(&disabled)
                .unwrap()
                .get("reasoning_effort")
                .is_none()
        );
    }
    let responses = profile(endpoint, ProtocolKind::OpenAiResponses);
    assert!(
        !OpenAiProvider::from_profile(&responses, model)
            .unwrap()
            .can_reduce_reasoning(retry.run())
    );
}

#[test]
fn official_deepseek_thinking_controls_are_explicit_and_opt_in() {
    let mut profile = profile("https://api.deepseek.com/v1", ProtocolKind::ChatCompletions);
    let run = RunId::new("output-limit").unwrap();
    assert!(
        OpenAiProvider::from_profile(&profile, "deepseek-flash")
            .unwrap()
            .can_reduce_reasoning(&run)
    );
    let body = OpenAiProvider::from_profile(&profile, "deepseek-flash")
        .unwrap()
        .request_body(&request(false))
        .unwrap();
    assert!(body.get("thinking").is_none());
    assert!(body.get("reasoning_effort").is_none());

    profile.task_reasoning_effort = Some(ReasoningEffort::Low);
    assert!(
        !OpenAiProvider::from_profile(&profile, "deepseek-flash")
            .unwrap()
            .can_reduce_reasoning(&run)
    );
    let body = OpenAiProvider::from_profile(&profile, "deepseek-flash")
        .unwrap()
        .request_body(&request(false))
        .unwrap();
    assert_eq!(body["thinking"]["type"], "enabled");
    assert_eq!(body["reasoning_effort"], "low");

    profile.task_reasoning_effort = Some(ReasoningEffort::Disabled);
    let provider = OpenAiProvider::from_profile(&profile, "deepseek-flash").unwrap();
    assert!(!provider.can_reduce_reasoning(&run));
    let body = provider.request_body(&request(false)).unwrap();
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("reasoning_effort").is_none());
    let summary = provider.request_body(&request(true)).unwrap();
    assert_eq!(summary["thinking"]["type"], "enabled");
    assert_eq!(summary["reasoning_effort"], "low");

    profile.endpoint = Some("https://api.deepseek.com.example.org/v1".into());
    assert!(OpenAiProvider::from_profile(&profile, "deepseek-flash").is_err());
}

fn profile(endpoint: &str, protocol: ProtocolKind) -> ProviderProfile {
    ProviderProfile::new_with_protocol(
        "local",
        "Local",
        AdapterKind::Direct,
        protocol,
        Some(endpoint.to_owned()),
        CredentialRef::env_var("NXA_TEST_UNUSED_TOKEN").unwrap(),
        "model",
    )
    .unwrap()
}

#[test]
fn exploration_adapter_checks_thinking_without_credentials_or_discovery() {
    use nxa_config::{ExplorationModel, ProviderSettings};

    let mut selection = ExplorationModel {
        id: "child".into(),
        vendor_model: "child-model".into(),
        provider: profile("https://api.example.com/v1", ProtocolKind::ChatCompletions),
        context_management: Default::default(),
    };
    let settings = ProviderSettings::default();
    assert!(OpenAiProvider::for_exploration(&selection, &settings).is_ok());
    selection.provider.task_reasoning_effort = Some(ReasoningEffort::Low);
    let error = OpenAiProvider::for_exploration(&selection, &settings)
        .err()
        .expect("unsupported endpoint");
    assert_eq!(
        error.category(),
        nxa_core::ErrorCategory::UnsupportedCapability
    );

    selection.provider.endpoint = Some("http://localhost:11434/v1".into());
    let adapter = OpenAiProvider::for_exploration(&selection, &settings).unwrap();
    let body = adapter.request_body(&request(false)).unwrap();
    assert_eq!(body["model"], "child-model");
    assert_eq!(body["reasoning_effort"], "low");
}

#[test]
fn configured_task_effort_is_opt_in_and_explicit_request_hint_wins() {
    let mut profile = profile("http://127.0.0.1:11434/v1", ProtocolKind::ChatCompletions);
    let baseline = OpenAiProvider::from_profile(&profile, "model").unwrap();
    let task = request(false)
        .with_conversation(vec![
            ModelContextItem::user_text("task").unwrap(),
            ModelContextItem::assistant_text_with_reasoning(
                "answer",
                "accepted answer",
                Some("accepted reasoning must remain".into()),
            )
            .unwrap(),
            ModelContextItem::user_text("continue").unwrap(),
        ])
        .unwrap()
        .with_max_output_tokens(4096)
        .unwrap();
    let baseline_body = baseline.request_body(&task).unwrap();
    assert!(baseline_body.get("reasoning_effort").is_none());
    for (setting, expected) in [
        (ReasoningEffort::Disabled, "none"),
        (ReasoningEffort::Low, "low"),
    ] {
        profile.task_reasoning_effort = Some(setting);
        let provider = OpenAiProvider::from_profile(&profile, "model").unwrap();
        let body = provider.request_body(&task).unwrap();
        assert_eq!(body["reasoning_effort"], expected);
        assert_eq!(
            body["messages"], baseline_body["messages"],
            "generation controls must not delete historical reasoning"
        );
        assert_eq!(body["max_tokens"], 4096);
        let summary = provider.request_body(&request(true)).unwrap();
        assert_eq!(
            summary["reasoning_effort"], "low",
            "explicit summary hint is independent of task default"
        );
        let explicit = provider
            .request_body(
                &task
                    .clone()
                    .with_reasoning_effort(ReasoningEffort::Disabled),
            )
            .unwrap();
        assert_eq!(explicit["reasoning_effort"], "none");
    }
    assert_eq!(
        task.reasoning_effort(),
        None,
        "encoding cannot mutate the request"
    );
}

#[test]
fn task_effort_is_rejected_on_unsupported_endpoints_before_network_io() {
    for (endpoint, protocol) in [
        ("https://api.example.com/v1", ProtocolKind::ChatCompletions),
        ("http://localhost:43210/v1", ProtocolKind::ChatCompletions),
        ("http://localhost:11434/v1", ProtocolKind::OpenAiResponses),
        ("http://localhost:11434/v1", ProtocolKind::AnthropicMessages),
    ] {
        let mut profile = profile(endpoint, protocol);
        assert!(OpenAiProvider::from_profile(&profile, "model").is_ok());
        profile.task_reasoning_effort = Some(ReasoningEffort::Disabled);
        let error = OpenAiProvider::from_profile(&profile, "model")
            .err()
            .expect("unsupported endpoint");
        assert_eq!(
            error.category(),
            nxa_core::ErrorCategory::UnsupportedCapability
        );
        assert_eq!(
            error.message(),
            "task reasoning effort requires an Ollama or official DeepSeek Chat Completions endpoint"
        );
    }
}
