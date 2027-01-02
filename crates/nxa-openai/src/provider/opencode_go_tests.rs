use super::*;
use nxa_core::{RunId, SessionId, TurnId};

fn request(session: Option<&str>, run: &str) -> ModelRequest {
    let request = ModelRequest::new(
        RunId::new(run).unwrap(),
        TurnId::new("turn").unwrap(),
        "profile",
        Vec::new(),
        None,
        1024,
    )
    .unwrap();
    match session {
        Some(id) => request.with_session(SessionId::new(id).unwrap()),
        None => request,
    }
}

fn provider(endpoint: &str, protocol: ProtocolKind) -> OpenAiProvider {
    OpenAiProvider::new_for_protocol(
        endpoint,
        CredentialRef::env_var("TEST_OPENCODE_KEY").unwrap(),
        "model",
        protocol,
    )
    .unwrap()
}

#[test]
fn free_auto_uses_one_complete_response_without_affecting_other_routes() {
    let request = request(Some("test"), "run");
    let auto = OpenAiProvider::free("free/Vireonix/auto").unwrap();
    let body = auto.request_body(&request).unwrap();
    assert_eq!(body["stream"], false);
    assert!(body.get("stream_options").is_none());
    let kilo = OpenAiProvider::free("free/Kilo/kilo-auto/free").unwrap();
    let kilo_body = kilo.request_body(&request).unwrap();
    assert_eq!(kilo_body["model"], "kilo-auto/free");
    assert_eq!(kilo_body["stream"], true);
    assert_eq!(kilo_body["stream_options"]["include_usage"], true);
}

#[test]
fn headers_are_stable_per_session_and_require_identity() {
    let provider = provider(
        "https://opencode.ai/inference/go/openai/v1",
        ProtocolKind::ChatCompletions,
    );
    let first = provider
        .opencode_go_headers(&request(Some("session-a"), "run-a"))
        .unwrap();
    let next = provider
        .opencode_go_headers(&request(Some("session-a"), "run-b"))
        .unwrap();
    let other = provider
        .opencode_go_headers(&request(Some("session-b"), "run-c"))
        .unwrap();
    assert_eq!(first, next);
    assert!(first.contains("x-opencode-session: session-a\r\n"));
    assert!(first.contains(concat!(
        "user-agent: nxa/",
        env!("CARGO_PKG_VERSION"),
        "\r\n"
    )));
    assert_ne!(first, other);
    assert!(
        provider
            .opencode_go_headers(&request(None, "run-d"))
            .is_err()
    );
}

#[test]
fn a_host_resolved_credential_value_bypasses_a_later_reference_lookup() {
    let provider = provider(
        "https://opencode.ai/inference/go/openai/v1",
        ProtocolKind::ChatCompletions,
    );
    assert!(provider.resolved_credential().is_none());
    let provider = provider.with_resolved_credential("resolved-secret");
    assert_eq!(
        provider.resolved_credential().as_deref(),
        Some("resolved-secret")
    );
}

#[test]
fn headers_never_reach_other_endpoints_or_protocols() {
    for endpoint in [
        "http://opencode.ai/inference/go/openai/v1",
        "https://opencode.ai:444/inference/go/openai/v1",
        "https://opencode.ai.evil.test/inference/go/openai/v1",
        "https://opencode.ai/inference/openai/v1",
        "https://opencode.ai/inference/go/openai/v1/other",
    ] {
        assert_eq!(
            provider(endpoint, ProtocolKind::ChatCompletions)
                .opencode_go_headers(&request(Some("session-a"), "run"))
                .unwrap(),
            ""
        );
    }
    assert_eq!(
        provider(
            "https://opencode.ai/inference/go/openai/v1",
            ProtocolKind::OpenAiResponses
        )
        .opencode_go_headers(&request(Some("session-a"), "run"))
        .unwrap(),
        ""
    );
}
