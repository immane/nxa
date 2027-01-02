use super::*;
use nxa_core::{ContextWindow, ContextWindowSource, ProviderPort};
use std::net::TcpListener;

fn adapter(endpoint: &str, protocol: ProtocolKind) -> OpenAiProvider {
    OpenAiProvider::new_for_protocol(
        endpoint,
        CredentialRef::env_var("CATALOG_TEST_UNUSED").unwrap(),
        "model-a",
        protocol,
    )
    .unwrap()
}

#[test]
#[ignore = "live: fetches the public models.dev catalog without provider credentials"]
fn live_opencode_go_catalog_discovery() {
    let provider = OpenAiProvider::new(
        "https://opencode.ai/inference/go/openai/v1",
        CredentialRef::env_var("CATALOG_TEST_UNUSED").unwrap(),
        "muse-spark-1.3-contributor",
    )
    .unwrap();
    let started = Instant::now();
    let provider = provider.discover_context_management();
    eprintln!("catalog lookup elapsed={:?}", started.elapsed());
    assert!(provider.context_management().window.is_some());
}

#[test]
fn catalog_requires_exact_provider_model_and_positive_u32_limit() {
    let json = br#"{"opencode-go":{"models":{"model-a":{"limit":{"context":1000000}},"zero":{"limit":{"context":0}},"huge":{"limit":{"context":4294967296}}}},"other":{"models":{"missing":{"limit":{"context":123}}}}}"#;
    assert_eq!(
        parse_opencode_go_context_window(json, "model-a"),
        Some(Some(1_000_000))
    );
    for model in ["Model-a", "missing"] {
        assert_eq!(parse_opencode_go_context_window(json, model), Some(None));
    }
    for model in ["zero", "huge"] {
        assert_eq!(parse_opencode_go_context_window(json, model), None);
    }
    assert_eq!(
        parse_opencode_go_context_window(b"not json", "model-a"),
        None
    );
}

#[test]
fn scope_and_configured_precedence() {
    let official = adapter(
        "https://opencode.ai/inference/go/openai/v1",
        ProtocolKind::ChatCompletions,
    );
    assert!(official.supports_context_discovery());
    assert!(official.context_management_for_run().1.is_none());
    assert!(
        official
            .clone()
            .with_deferred_context_discovery()
            .context_management_for_run()
            .1
            .is_some()
    );
    for endpoint in [
        "http://opencode.ai/inference/go/openai/v1",
        "https://opencode.ai:444/inference/go/openai/v1",
        "https://opencode.ai.example/inference/go/openai/v1",
        "https://opencode.ai/inference/go/openai/v2",
    ] {
        assert!(!adapter(endpoint, ProtocolKind::ChatCompletions).supports_context_discovery());
    }
    assert!(
        !adapter(
            "https://opencode.ai/inference/go/openai/v1",
            ProtocolKind::OpenAiResponses
        )
        .supports_context_discovery()
    );
    let settings = nxa_core::ContextManagementSettings {
        window: Some(ContextWindow::new(42_000, ContextWindowSource::Configured).unwrap()),
        ..Default::default()
    };
    assert_eq!(
        official
            .with_context_management(settings)
            .discover_context_management()
            .context_management(),
        settings
    );
}

#[test]
fn catalog_request_is_unauthenticated_and_worker_finishes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        let mut byte = [0; 1];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        let body = r#"{"opencode-go":{"models":{"model-a":{"limit":{"context":1000000}}}}}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
        String::from_utf8(request).unwrap()
    });
    let official = adapter(
        "https://opencode.ai/inference/go/openai/v1",
        ProtocolKind::ChatCompletions,
    );
    let catalog = adapter(&format!("http://{address}"), ProtocolKind::ChatCompletions);
    let discovery = official.discover_opencode_go_from(&catalog);
    assert!(discovery.cacheable);
    let window = official
        .apply_discovered_context(discovery.window)
        .context_management()
        .window
        .unwrap();
    assert_eq!(window.tokens(), 1_000_000);
    assert_eq!(window.source(), ContextWindowSource::ModelMetadata);
    let request = worker.join().unwrap();
    assert!(request.starts_with("GET /api.json HTTP/1.1\r\n"));
    assert!(!request.to_ascii_lowercase().contains("authorization"));
    assert!(request.contains(concat!("user-agent: nxa/", env!("CARGO_PKG_VERSION"))));
}
