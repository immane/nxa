#![forbid(unsafe_code)]

//! Adapter coverage against a loopback mock speaking the Chat Completions
//! dialect: message/tool mapping, finish reasons, usage honesty, HTTP and
//! transport failures, credential gating, cancellation, deadlines, and
//! construction validation. No external network is ever touched.

#[path = "provider_openai/discovery.rs"]
mod discovery;
#[path = "provider_openai/events.rs"]
mod events;
#[path = "provider_openai/limits.rs"]
mod limits;
#[path = "provider_openai/reasoning.rs"]
mod reasoning;
#[path = "provider_openai/replay.rs"]
mod replay;
#[path = "provider_openai/retry.rs"]
mod retry;
#[path = "provider_openai/streaming.rs"]
mod streaming;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[allow(unused_imports)]
use nxa_config::{AdapterKind, CredentialRef, ProviderProfile};
#[allow(unused_imports)]
use nxa_core::{
    CallId, CancellationToken, ContinuationData, EffectState, ErrorCategory, Evidence,
    ExecutionStatus, FinishReason, M0_REVISION, ModelContextItem, ModelInstructions, ModelRequest,
    NormalizedArgs, ProviderContext, ProviderEvent, ProviderPort, RetryGuidance, RunId, ToolCall,
    ToolId, ToolOutcome, ToolSpec, TurnFinished, TurnId, Usage, UsageFinality,
};
use nxa_openai::OpenAiProvider;
use serde_json::Value;

/// Observed mock interaction: connection count plus the raw request bytes.
struct Served {
    hits: Arc<AtomicUsize>,
    request: Arc<Mutex<Vec<u8>>>,
}

/// Serves one canned HTTP response after an optional delay, then closes.
fn serve(status: u16, body: &str, delay: Duration) -> (String, Served) {
    serve_n(status, body, delay, 1)
}

/// Serves the same response for a bounded number of connections.
fn serve_n(status: u16, body: &str, delay: Duration, requests: usize) -> (String, Served) {
    serve_sequence(&vec![status; requests], body, delay)
}

/// Serves one response status per connection, allowing retry tests to end
/// with a non-retryable response rather than waiting through the full policy.
fn serve_sequence(statuses: &[u16], body: &str, delay: Duration) -> (String, Served) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("loopback binds");
    let port = listener.local_addr().expect("port known").port();
    let served = Served {
        hits: Arc::new(AtomicUsize::new(0)),
        request: Arc::new(Mutex::new(Vec::new())),
    };
    let captured = Served {
        hits: Arc::clone(&served.hits),
        request: Arc::clone(&served.request),
    };
    let body = body.to_owned();
    let statuses = statuses.to_vec();
    std::thread::spawn(move || {
        for status in statuses {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match stream.read_exact(&mut byte) {
                    Ok(()) => head.push(byte[0]),
                    Err(_) => break,
                }
                if head.len() > 65_536 {
                    break;
                }
            }
            let length: usize = String::from_utf8_lossy(&head)
                .lines()
                .filter_map(|line| {
                    line.strip_prefix("content-length:")
                        .or_else(|| line.strip_prefix("Content-Length:"))
                })
                .filter_map(|value| value.trim().parse().ok())
                .next()
                .unwrap_or(0);
            let mut rest = vec![0u8; length.min(1_048_576)];
            let _ = stream.read_exact(&mut rest);
            captured
                .request
                .lock()
                .expect("request log writable")
                .extend_from_slice(&head);
            captured
                .request
                .lock()
                .expect("request log writable")
                .extend_from_slice(&rest);
            captured.hits.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(delay);
            let response = format!(
                "HTTP/1.1 {status} Test\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (format!("http://127.0.0.1:{port}/v1"), served)
}

/// Credential that resolves in practice (`PATH` is set and non-empty in
/// every test runner); values are never asserted.
fn present_credential() -> CredentialRef {
    CredentialRef::env_var("PATH").expect("credential reference builds")
}

fn provider(base: &str) -> OpenAiProvider {
    OpenAiProvider::new(base, present_credential(), "test-model").expect("provider builds")
}

fn live_context() -> ProviderContext {
    ProviderContext::new(Duration::from_secs(60), false, None)
}

fn base_request() -> ModelRequest {
    ModelRequest::new(
        RunId::new("run-1").expect("valid"),
        TurnId::new("turn-1").expect("valid"),
        "web-test",
        Vec::new(),
        None,
        4096,
    )
    .expect("request builds")
}

fn result_for(call: &str, item: &str, provider_ref: &str) -> ModelContextItem {
    ModelContextItem::tool_result(
        CallId::new(call).unwrap(),
        item,
        provider_ref,
        ToolId::new("host_read", M0_REVISION).unwrap(),
        ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownNotApplied,
            Evidence::HostObserved,
            "observed result",
            false,
        )
        .unwrap(),
    )
    .unwrap()
}

fn failed(events: Vec<ProviderEvent>) -> (ErrorCategory, nxa_core::RetryGuidance) {
    assert_eq!(events.len(), 1, "failures are single events: {events:?}");
    match &events[0] {
        ProviderEvent::Failed(error) => (error.category(), error.retry()),
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn finished(events: &[ProviderEvent]) -> &TurnFinished {
    let terminals: Vec<&TurnFinished> = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TurnFinished(finished) => Some(finished),
            _ => None,
        })
        .collect();
    assert_eq!(terminals.len(), 1, "exactly one terminal: {events:?}");
    assert!(
        matches!(events.last(), Some(ProviderEvent::TurnFinished(_))),
        "the terminal event is last"
    );
    terminals.into_iter().next().expect("one terminal")
}

fn stop_body(text: &str) -> String {
    format!(
        r#"{{"id":"chatcmpl-1","choices":[{{"message":{{"role":"assistant","content":{text:?}}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":3}}}}"#
    )
}

/// Serves one canned raw HTTP response head plus body, then closes. Used for
/// SSE (`text/event-stream`) and chunked-framing cases the JSON helper
/// cannot express.
fn serve_raw(head: &str, body: &str) -> (String, Served) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("loopback binds");
    let port = listener.local_addr().expect("port known").port();
    let served = Served {
        hits: Arc::new(AtomicUsize::new(0)),
        request: Arc::new(Mutex::new(Vec::new())),
    };
    let captured = Served {
        hits: Arc::clone(&served.hits),
        request: Arc::clone(&served.request),
    };
    let head = head.to_owned();
    let body = body.to_owned();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
        let mut seen = Vec::new();
        let mut byte = [0u8; 1];
        while !seen.ends_with(b"\r\n\r\n") {
            match stream.read_exact(&mut byte) {
                Ok(()) => seen.push(byte[0]),
                Err(_) => break,
            }
            if seen.len() > 65_536 {
                break;
            }
        }
        let length: usize = String::from_utf8_lossy(&seen)
            .lines()
            .filter_map(|line| {
                line.strip_prefix("content-length:")
                    .or_else(|| line.strip_prefix("Content-Length:"))
            })
            .filter_map(|value| value.trim().parse().ok())
            .next()
            .unwrap_or(0);
        let mut rest = vec![0u8; length.min(1_048_576)];
        let _ = stream.read_exact(&mut rest);
        captured
            .request
            .lock()
            .expect("request log writable")
            .extend_from_slice(&seen);
        captured
            .request
            .lock()
            .expect("request log writable")
            .extend_from_slice(&rest);
        captured.hits.fetch_add(1, Ordering::SeqCst);
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body.as_bytes());
    });
    (format!("http://127.0.0.1:{port}/v1"), served)
}

fn sse_head(body_len: usize) -> String {
    format!(
        "HTTP/1.1 200 Test\r\ncontent-type: text/event-stream\r\ncontent-length: {body_len}\r\nconnection: close\r\n\r\n"
    )
}

/// Shape-only diagnostics name the failing field without echoing values.
fn failed_message(events: Vec<ProviderEvent>) -> (ErrorCategory, String) {
    assert_eq!(events.len(), 1, "failures are single events: {events:?}");
    match &events[0] {
        ProviderEvent::Failed(error) => (error.category(), error.message().to_owned()),
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[cfg(unix)]
mod webvm_bridge_tests {
    use super::*;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread::JoinHandle;

    const MAGIC: &[u8; 4] = b"NXB1";

    struct Exchange {
        metadata: Value,
        body: Vec<u8>,
    }

    struct FakeBridge {
        path: PathBuf,
        hits: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for FakeBridge {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn read_frame(stream: &mut UnixStream) -> std::io::Result<(u8, Vec<u8>)> {
        let mut header = [0u8; 12];
        stream.read_exact(&mut header)?;
        if &header[..4] != MAGIC {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "bad bridge magic",
            ));
        }
        let length = u32::from_be_bytes([header[8], header[9], header[10], header[11]]) as usize;
        let mut payload = vec![0u8; length];
        stream.read_exact(&mut payload)?;
        Ok((header[4], payload))
    }

    fn write_frame(stream: &mut UnixStream, frame_type: u8, payload: &[u8]) {
        let mut frame = Vec::with_capacity(12 + payload.len());
        frame.extend_from_slice(MAGIC);
        frame.push(frame_type);
        frame.push(0);
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(payload);
        let _ = stream.write_all(&frame);
    }

    fn read_request(stream: &mut UnixStream) -> Option<Exchange> {
        let mut meta_len = None;
        let mut meta = Vec::new();
        let mut body = Vec::new();
        loop {
            let (frame_type, payload) = read_frame(stream).ok()?;
            match frame_type {
                1 => {
                    if payload.len() < 4 {
                        return None;
                    }
                    meta_len =
                        Some(
                            u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]])
                                as usize,
                        );
                    meta.extend_from_slice(&payload[4..]);
                }
                2 => meta.extend_from_slice(&payload),
                3 => body.extend_from_slice(&payload),
                4 => break,
                _ => return None,
            }
        }
        if Some(meta.len()) != meta_len {
            return None;
        }
        let metadata = serde_json::from_slice(&meta).ok()?;
        Some(Exchange { metadata, body })
    }

    fn send_response(
        stream: &mut UnixStream,
        status: u16,
        headers: &[(&str, &str)],
        body: &[u8],
        split_head: bool,
    ) {
        let metadata = serde_json::to_vec(&serde_json::json!({
            "status": status,
            "headers": headers
                .iter()
                .map(|(name, value)| serde_json::json!([name, value]))
                .collect::<Vec<_>>(),
        }))
        .unwrap();
        if split_head && metadata.len() > 8 {
            let cut = metadata.len() / 2;
            let mut head = Vec::with_capacity(4 + cut);
            head.extend_from_slice(&(metadata.len() as u32).to_be_bytes());
            head.extend_from_slice(&metadata[..cut]);
            write_frame(stream, 0x81, &head);
            write_frame(stream, 0x82, &metadata[cut..]);
        } else {
            let mut head = Vec::with_capacity(4 + metadata.len());
            head.extend_from_slice(&(metadata.len() as u32).to_be_bytes());
            head.extend_from_slice(&metadata);
            write_frame(stream, 0x81, &head);
        }
        for chunk in body.chunks(7) {
            write_frame(stream, 0x83, chunk);
        }
        write_frame(stream, 0x84, &[]);
    }

    fn start(handler: impl Fn(&Exchange, &mut UnixStream) + Send + Sync + 'static) -> FakeBridge {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let suffix = NEXT.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "nxa-webvm-bridge-{}-{suffix}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("socket binds");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let hits = Arc::clone(&hits);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).ok();
                            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                            if let Some(exchange) = read_request(&mut stream) {
                                hits.fetch_add(1, Ordering::SeqCst);
                                handler(&exchange, &mut stream);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            })
        };
        FakeBridge {
            path,
            hits,
            stop,
            thread: Some(thread),
        }
    }

    #[test]
    fn bridge_transport_streams_structured_https_request_and_response() {
        let bridge = start(|exchange, stream| {
            assert_eq!(exchange.metadata["method"], "POST");
            let url = exchange.metadata["url"].as_str().expect("url");
            assert!(url.starts_with("https://bridge.invalid"), "{url}");
            assert!(url.ends_with("/v1/chat/completions"), "{url}");
            let headers = exchange.metadata["headers"].as_object().expect("headers");
            assert!(
                headers["authorization"]
                    .as_str()
                    .is_some_and(|value| value.starts_with("Bearer "))
            );
            assert_eq!(headers["content-type"], "application/json");
            assert!(!headers.contains_key("host"));
            assert!(!headers.contains_key("content-length"));
            let body: Value = serde_json::from_slice(&exchange.body).expect("JSON body");
            assert_eq!(body["model"], "test-model");
            assert_eq!(body["stream"], true);
            assert_eq!(body["messages"][0]["content"], "hi");
            let response = stop_body("bridge-ok");
            send_response(
                stream,
                200,
                &[("content-type", "application/json")],
                response.as_bytes(),
                true,
            );
        });
        let provider = OpenAiProvider::new(
            "https://bridge.invalid/v1",
            present_credential(),
            "test-model",
        )
        .expect("provider builds")
        .with_webvm_bridge_socket(&bridge.path);
        let request = base_request()
            .with_conversation(vec![ModelContextItem::user_text("hi").expect("valid")])
            .expect("conversation");
        let events = provider.stream(&request, &live_context());
        assert_eq!(bridge.hits.load(Ordering::SeqCst), 1);
        assert!(matches!(
            &events[0],
            ProviderEvent::TextDelta { item_key, text }
                if item_key == "item-0" && text == "bridge-ok"
        ));
        let terminal = finished(&events);
        assert_eq!(terminal.reason(), FinishReason::Stop);
        assert_eq!(
            terminal.usage(),
            Usage::new(Some(10), Some(3), UsageFinality::Final)
        );
    }

    #[test]
    fn bridge_transport_does_not_replay_uncertain_fetch_failures() {
        let bridge = start(|_exchange, stream| {
            write_frame(
                stream,
                0x85,
                br#"{"code":"network","message":"CORS blocked"}"#,
            );
        });
        let provider = OpenAiProvider::new(
            "https://bridge.invalid/v1",
            present_credential(),
            "test-model",
        )
        .expect("provider builds")
        .with_webvm_bridge_socket(&bridge.path);
        let (category, retry) = failed(provider.stream(&base_request(), &live_context()));
        assert_eq!(category, ErrorCategory::Protocol);
        assert_eq!(retry, RetryGuidance::DoNotRetry);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(
            bridge.hits.load(Ordering::SeqCst),
            1,
            "a failed browser fetch must not replay the POST"
        );
    }

    #[test]
    fn bridge_transport_serves_metadata_discovery() {
        let bridge = start(|exchange, stream| {
            assert_eq!(exchange.metadata["method"], "GET");
            let url = exchange.metadata["url"].as_str().expect("url");
            assert!(url.ends_with("/v1/models"), "{url}");
            let headers = exchange.metadata["headers"].as_object().expect("headers");
            assert_eq!(headers["authorization"], "Bearer discover-key");
            assert!(exchange.body.is_empty());
            send_response(
                stream,
                200,
                &[("content-type", "application/json")],
                br#"{"data":[{"id":"m1"},{"id":"m2"}]}"#,
                false,
            );
        });
        let provider = OpenAiProvider::new("https://bridge.invalid/v1", present_credential(), "m1")
            .expect("provider builds")
            .with_webvm_bridge_socket(&bridge.path);
        let models = provider.list_models("discover-key").expect("catalog");
        assert_eq!(models, ["m1", "m2"]);
        assert_eq!(bridge.hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn bridge_transport_lists_models_beyond_one_thousand() {
        let bridge = start(|_exchange, stream| {
            let entries = (0..1005)
                .map(|index| format!(r#"{{"id":"model-{index:04}"}}"#))
                .collect::<Vec<_>>()
                .join(",");
            let body = format!(r#"{{"data":[{entries}]}}"#);
            let metadata = serde_json::to_vec(&serde_json::json!({
                "status": 200,
                "headers": [["content-type", "application/json"]],
            }))
            .expect("response metadata");
            let mut head = Vec::with_capacity(4 + metadata.len());
            head.extend_from_slice(&(metadata.len() as u32).to_be_bytes());
            head.extend_from_slice(&metadata);
            write_frame(stream, 0x81, &head);
            for chunk in body.as_bytes().chunks(512) {
                write_frame(stream, 0x83, chunk);
            }
            write_frame(stream, 0x84, &[]);
        });
        let provider = OpenAiProvider::new("https://bridge.invalid/v1", present_credential(), "m1")
            .expect("provider builds")
            .with_webvm_bridge_socket(&bridge.path);
        let models = provider.list_models("discover-key").expect("catalog");
        assert_eq!(models.len(), 1005);
        assert_eq!(models.first().map(String::as_str), Some("model-0000"));
        assert_eq!(models.last().map(String::as_str), Some("model-1004"));
    }

    #[test]
    fn bridge_transport_cancellation_terminates_the_stream() {
        let bridge = start(|_exchange, stream| {
            std::thread::sleep(Duration::from_millis(250));
            write_frame(stream, 0x84, &[]);
        });
        let provider = OpenAiProvider::new(
            "https://bridge.invalid/v1",
            present_credential(),
            "test-model",
        )
        .expect("provider builds")
        .with_webvm_bridge_socket(&bridge.path);
        let token = CancellationToken::new();
        let context = ProviderContext::new(Duration::from_secs(5), false, None)
            .with_control(token.clone(), Instant::now() + Duration::from_secs(5));
        let cancel = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            token.cancel();
        });
        let (category, retry) = failed(provider.stream(&base_request(), &context));
        cancel.join().unwrap();
        assert_eq!(category, ErrorCategory::Cancelled);
        assert_eq!(retry, RetryGuidance::DoNotRetry);
        assert_eq!(bridge.hits.load(Ordering::SeqCst), 1);
    }
}
