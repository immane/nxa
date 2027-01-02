mod authentication;
mod connection;
mod history;
mod inbox;
mod projects;
mod routing;
mod session;
mod settings;
mod submission;

use super::*;
use nxa_config::{AdapterKind, CredentialRef, ModelEntry, ProviderProfile};
use nxa_core::{ErrorCategory, FinishReason, ToolRegistration, TurnId};
use nxa_runtime::RuntimeConfig;

fn delivery_event(seq: u64, terminal: bool, text: &str) -> nxa_core::RunEvent {
    let payload = if terminal {
        nxa_core::EventPayload::RunFinished(
            nxa_core::RunFinished::new(
                nxa_core::RunOutcome::Completed,
                nxa_core::PersistenceState::Ephemeral,
                None,
            )
            .expect("valid terminal"),
        )
    } else {
        nxa_core::EventPayload::AssistantTextDelta(
            nxa_core::AssistantText::new(
                TurnId::new("delivery-turn").expect("valid"),
                "item",
                text,
            )
            .expect("valid text"),
        )
    };
    nxa_core::RunEvent::new(
        SessionId::new("delivery-session").expect("valid"),
        RunId::new("delivery-run").expect("valid"),
        seq,
        payload,
    )
}

struct FailingWriter {
    remaining: usize,
    fail_flush: bool,
}

impl Write for FailingWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.remaining == 0 {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        let written = bytes.len().min(self.remaining);
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.fail_flush {
            Err(std::io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}

fn written_sequences(bytes: &[u8]) -> Vec<u64> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .map(|seq| seq.parse().expect("sequence"))
        .collect()
}

/// Live demo context: a 60s elapsed reading, never cancelled, no
/// credential, so the served script is never short-circuited.
fn live_context() -> ProviderContext {
    ProviderContext::new(Duration::from_secs(60), false, None)
}

/// One demo request for `run`/`turn` with no tools and no continuation.
fn request(run: &str, turn: &str) -> ModelRequest {
    ModelRequest::new(
        RunId::new(run).expect("valid"),
        TurnId::new(turn).expect("valid"),
        WEB_PROFILE,
        vec![],
        None,
        1024,
    )
    .expect("valid request builds")
}

/// Returns the batch's single terminal event, asserting it is last: a
/// script that continued past its terminal would be a fake-contract bug,
/// not a wrapper behavior.
fn terminal(events: &[ProviderEvent]) -> &ProviderEvent {
    assert!(!events.is_empty(), "every invocation returns a terminal");
    let terminals: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, event)| event.is_terminal())
        .map(|(index, _)| index)
        .collect();
    assert_eq!(terminals.len(), 1, "exactly one terminal event");
    assert_eq!(terminals[0], events.len() - 1, "the terminal event is last");
    &events[terminals[0]]
}

/// Provider references proposed by one invocation, in declared order.
fn ready_refs(events: &[ProviderEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::ToolCallReady(candidate) => Some(candidate.provider_ref()),
            _ => None,
        })
        .collect()
}

/// Locks the live per-run state. The inner fake is observable only from
/// inside this module, and its call counter plus request log are what
/// prove whether the shared script survived or was replaced.
fn state(provider: &PerRunProvider) -> std::sync::MutexGuard<'_, PerRunState> {
    provider.current.lock().expect("demo provider lockable")
}

/// One provider whose credential cannot resolve. The name is chosen so
/// that no environment defines it, which is the only way to exercise the
/// refusal without mutating the process environment.
fn gated_config() -> UserConfig {
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new(
                "gated",
                "Gated",
                AdapterKind::Direct,
                None,
                CredentialRef::env_var("NXA_SERVER_UNIT_ABSENT_7C1E").expect("valid"),
                "m",
            )
            .expect("valid provider builds"),
        )
        .expect("provider admits");
    config
        .add_model(ModelEntry::new("gated-fast", "gated", "f").expect("valid"))
        .expect("model admits");
    config
}

/// A server carrying `gated_config` and no path, on a current handle.
fn server_with_gated_config() -> (Server, tokio::runtime::Runtime) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("unit executor builds");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(gated_config(), None);
    (server, runtime)
}

/// A JSON submit body naming the given optional selection fields.
fn submit_body(provider: Option<&str>, model: Option<&str>) -> Value {
    let mut body = serde_json::Map::new();
    body.insert("input".to_owned(), serde_json::json!("unit task"));
    if let Some(provider) = provider {
        body.insert("provider".to_owned(), serde_json::json!(provider));
    }
    if let Some(model) = model {
        body.insert("model".to_owned(), serde_json::json!(model));
    }
    Value::Object(body)
}

fn extension_test_request(
    method: &str,
    path: &str,
    token: &str,
    operation: Option<&str>,
    body: &str,
) -> Request {
    let mut headers = HashMap::new();
    headers.insert("x-nxa-grant".to_owned(), token.to_owned());
    headers.insert("x-nxa-installation".to_owned(), "a".repeat(64));
    if let Some(operation) = operation {
        headers.insert("x-nxa-operation".to_owned(), operation.to_owned());
    }
    Request {
        method: method.to_owned(),
        path: path.to_owned(),
        headers,
        body: body.as_bytes().to_vec(),
    }
}

fn extension_test_control() -> (Arc<nxa_extensions::control::ExtensionControl>, String) {
    let control = Arc::new(nxa_extensions::control::ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(nxa_extensions::control::GrantSpec {
            principal: "planner".into(),
            installation: "a".repeat(64),
            generation: 1,
            project: "default".into(),
            models: vec!["m".into()],
            operations: std::collections::BTreeSet::from([
                nxa_extensions::control::Operation::SessionCreate,
                nxa_extensions::control::Operation::RunSubmit,
                nxa_extensions::control::Operation::RunCancel,
                nxa_extensions::control::Operation::RunSnapshot,
                nxa_extensions::control::Operation::RunObserve,
            ]),
            max_sessions: 1,
            max_runs: 1,
            expires_ms: 1_000,
        })
        .expect("grant issues");
    (control, token)
}

fn check_submit_revocation(run_created: bool) {
    let (control, token) = extension_test_control();
    // Dropping the gate lets the provider respond immediately.
    let (mock_port, _, _) = blocking_chat_provider();
    let (entered, entered_wait) = std::sync::mpsc::sync_channel(0);
    let (release, release_wait) = std::sync::mpsc::sync_channel(0);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let root = std::env::temp_dir().join(format!(
        "nxa-extension-gate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new_with_protocol(
                "mock",
                "Mock",
                AdapterKind::Direct,
                nxa_config::ProtocolKind::ChatCompletions,
                Some(format!("http://127.0.0.1:{mock_port}/v1")),
                CredentialRef::env_var("HOME").expect("credential ref"),
                "mock-model",
            )
            .expect("provider"),
        )
        .expect("provider admits");
    config
        .add_model(ModelEntry::new("m", "mock", "mock-model").expect("model"))
        .expect("model admits");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(config, None);
    server
        .set_tools_mode(ToolsMode::RealFiles { root: root.clone() })
        .expect("tools");
    server.set_auth_token(&"c".repeat(64)).expect("bearer");
    server.set_extension_control(Arc::clone(&control));
    let release_wait = Mutex::new(release_wait);
    let gate = Arc::new(move || {
        let _ = entered.send(());
        release_wait
            .lock()
            .expect("gate wait lockable")
            .recv_timeout(Duration::from_secs(5))
            .expect("release after revocation");
    });
    if run_created {
        server.extension_before_submit_finish = Some(gate);
    } else {
        server.extension_before_dispatch = Some(gate);
    }
    let server = Arc::new(server);

    let created = server.extension_route(
        &extension_test_request(
            "POST",
            "/extensions/v1/sessions",
            &token,
            Some("create-1"),
            r#"{"provider":"mock","model":"m"}"#,
        ),
        &control,
    );
    assert_eq!(created.status, 201);
    let session: Value = serde_json::from_slice(&created.body).unwrap();
    let session = session["session"].as_str().expect("session").to_owned();
    let path = format!("/extensions/v1/sessions/{session}/runs");
    let dispatch = {
        let server = Arc::clone(&server);
        let control = Arc::clone(&control);
        let token = token.clone();
        let path = path.clone();
        std::thread::spawn(move || {
            let request = extension_test_request(
                "POST",
                &path,
                &token,
                Some("submit-gate"),
                r#"{"input":"held"}"#,
            );
            server.extension_route(&request, &control)
        })
    };
    entered_wait
        .recv_timeout(Duration::from_secs(5))
        .expect("dispatch gate reached after admission");
    let admitted = control.inspect(&token).expect("host inspect");
    assert!(!admitted.revoked);
    assert_eq!(admitted.accepted_runs, 1);
    assert!(admitted.accepted_operations.contains(&(
        "submit-gate".to_owned(),
        nxa_extensions::control::ReceiptInspection::Pending
    )));
    let duplicate = server.extension_route(
        &extension_test_request(
            "POST",
            &path,
            &token,
            Some("submit-gate"),
            r#"{"input":"held"}"#,
        ),
        &control,
    );
    assert_eq!(duplicate.status, 409, "a pending operation admits once");
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
    assert!(control.revoke(&token));
    let revoked = control.inspect(&token).expect("revoked host inspect");
    assert!(revoked.revoked);
    assert_eq!(revoked.accepted_runs, 1);
    assert!(revoked.accepted_operations.contains(&(
        "submit-gate".to_owned(),
        nxa_extensions::control::ReceiptInspection::Pending
    )));
    release.send(()).unwrap();
    let response = dispatch.join().expect("dispatch thread");
    assert_eq!(response.status, 401);
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    assert!(body.get("run").is_none());
    assert!(body.get("reply").is_none());
    let finished = control.inspect(&token).expect("finished host inspect");
    assert_eq!(finished.accepted_runs, u32::from(run_created));
    let receipt = control
        .inspect_operation(
            &nxa_extensions::control::OperationScope {
                principal: "planner".into(),
                installation: "a".repeat(64),
                generation: 1,
            },
            "submit-gate",
        )
        .expect("host retains the disposition after revocation");
    assert_eq!(receipt.correlation.run.is_some(), run_created);
    assert!(finished.accepted_operations.contains(&(
        "submit-gate".to_owned(),
        nxa_extensions::control::ReceiptInspection::Finished {
            status: if run_created { 201 } else { 401 }
        }
    )));
    drop(server);
    drop(runtime);
    std::fs::remove_dir_all(root).unwrap();
}

fn blocking_chat_provider() -> (
    u16,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (started, request_seen) = std::sync::mpsc::sync_channel(1);
    let (release, release_wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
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
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|value| value.trim().parse().ok())
                })
                .unwrap_or(0);
            let mut body = vec![0u8; length.min(1_048_576)];
            let _ = stream.read_exact(&mut body);
            let _ = started.send(());
            let _ = release_wait.recv_timeout(Duration::from_secs(10));
            let payload = r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, request_seen, release)
}
