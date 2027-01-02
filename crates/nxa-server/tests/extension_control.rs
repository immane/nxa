#![forbid(unsafe_code)]

//! Experimental scoped-control adapter over real HTTP, runtime and loopback
//! provider. The dedicated peer server uses the same adapter privately;
//! its loopback listener does not expose these routes.

mod authorization;
mod discovery;
mod events;
mod ownership;
mod quotas;
mod replay;
mod restoration;

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use nxa_extensions::control::{
    ExtensionControl, GrantSpec, Operation, OperationScope, ReceiptInspection,
};
use nxa_server::Server;
use nxa_server::projects::ProjectCatalog;
use serde_json::{Value, json};

use crate::support::{Mock, serve_mock, serve_mock_with_rejection};

const INSTALLATION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_INSTALLATION: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const BEARER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn round_trip(port: u16, raw: &str) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    stream.write_all(raw.as_bytes()).expect("writes");
    let mut body = Vec::new();
    stream.read_to_end(&mut body).expect("reads");
    let separator = body
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("framed");
    let head = String::from_utf8(body[..separator].to_vec()).expect("head");
    let status = head
        .split_whitespace()
        .nth(1)
        .expect("status")
        .parse()
        .expect("status number");
    (status, body[separator + 4..].to_vec())
}

fn send_with_headers(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> (u16, Vec<u8>) {
    let body = body.unwrap_or("");
    let mut raw = format!("{method} {path} HTTP/1.1\r\n");
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        raw.push_str(&format!("host: 127.0.0.1:{port}\r\n"));
    }
    for (name, value) in headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    raw.push_str(&format!("content-length: {}\r\n\r\n{body}", body.len()));
    round_trip(port, &raw)
}

fn parse(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

fn extension_headers(
    token: &str,
    installation: &str,
    operation: Option<&str>,
) -> Vec<(String, String)> {
    let mut headers = vec![
        ("x-nxa-grant".to_owned(), token.to_owned()),
        ("x-nxa-installation".to_owned(), installation.to_owned()),
    ];
    if let Some(operation) = operation {
        headers.push(("x-nxa-operation".to_owned(), operation.to_owned()));
    }
    headers
}

fn request_bytes(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> (u16, Vec<u8>) {
    send_with_headers(port, method, path, headers, body)
}

fn extension_request(
    port: u16,
    method: &str,
    path: &str,
    token: &str,
    installation: &str,
    operation: Option<&str>,
    body: Option<&str>,
) -> (u16, Value) {
    let headers = extension_headers(token, installation, operation);
    let (status, bytes) = request_bytes(port, method, path, &headers, body);
    (status, parse(&bytes))
}

fn bearer_request(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
    let headers = vec![("authorization".to_owned(), format!("Bearer {BEARER}"))];
    let (status, bytes) = request_bytes(port, method, path, &headers, body);
    (status, parse(&bytes))
}

fn temp(tag: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let path = std::env::temp_dir().join(format!("nxa-ext-{tag}-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

fn configured(endpoint: &str) -> nxa_config::UserConfig {
    let mut config = nxa_config::UserConfig::default_config();
    config
        .add_provider(
            nxa_config::ProviderProfile::new_with_protocol(
                "mock",
                "Mock",
                nxa_config::AdapterKind::Direct,
                nxa_config::ProtocolKind::ChatCompletions,
                Some(endpoint.to_owned()),
                nxa_config::CredentialRef::env_var("HOME").expect("ref"),
                "mock-model",
            )
            .expect("provider"),
        )
        .expect("add provider");
    for (id, name) in [("m", "mock-model"), ("other", "mock-model-2")] {
        config
            .add_model(nxa_config::ModelEntry::new(id, "mock", name).expect("model"))
            .expect("add model");
    }
    config
}

#[allow(clippy::too_many_arguments)]
fn issue_grant(
    control: &ExtensionControl,
    principal: &str,
    project: &str,
    generation: u64,
    operations: impl IntoIterator<Item = Operation>,
    max_sessions: u32,
    max_runs: u32,
    expires_ms: u64,
) -> String {
    control
        .issue(GrantSpec {
            principal: principal.into(),
            installation: INSTALLATION.into(),
            generation,
            project: project.into(),
            models: vec!["m".into()],
            operations: operations.into_iter().collect::<BTreeSet<_>>(),
            max_sessions,
            max_runs,
            expires_ms,
        })
        .expect("grant issues")
}

fn all_operations() -> impl IntoIterator<Item = Operation> {
    [
        Operation::SessionCreate,
        Operation::RunSubmit,
        Operation::RunCancel,
        Operation::RunSnapshot,
        Operation::RunObserve,
        Operation::QueueAdd,
        Operation::RunSteer,
        Operation::SessionRestore,
    ]
}

fn spawn(control: Arc<ExtensionControl>, endpoint: &str) -> (u16, PathBuf, PathBuf) {
    spawn_with_store(control, endpoint, None)
}

fn spawn_with_store(
    control: Arc<ExtensionControl>,
    endpoint: &str,
    store: Option<nxa_runtime::SessionStoreHandle>,
) -> (u16, PathBuf, PathBuf) {
    spawn_with_store_and_bindings(control, endpoint, store, None)
}

fn spawn_with_store_and_bindings(
    control: Arc<ExtensionControl>,
    endpoint: &str,
    store: Option<nxa_runtime::SessionStoreHandle>,
    bindings_dir: Option<PathBuf>,
) -> (u16, PathBuf, PathBuf) {
    spawn_configured(control, endpoint, store, bindings_dir, None)
}

fn spawn_with_limits(
    control: Arc<ExtensionControl>,
    endpoint: &str,
    limits: nxa_core::Limits,
) -> (u16, PathBuf, PathBuf) {
    spawn_configured(control, endpoint, None, None, Some(limits))
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn spawn_development(control: Arc<ExtensionControl>, endpoint: &str) -> (u16, PathBuf, PathBuf) {
    spawn_configured_with_mode(control, endpoint, None, None, None, true)
}

fn spawn_configured(
    control: Arc<ExtensionControl>,
    endpoint: &str,
    store: Option<nxa_runtime::SessionStoreHandle>,
    bindings_dir: Option<PathBuf>,
    limits: Option<nxa_core::Limits>,
) -> (u16, PathBuf, PathBuf) {
    spawn_configured_with_mode(control, endpoint, store, bindings_dir, limits, false)
}

fn spawn_with_profiles(
    control: Arc<ExtensionControl>,
    endpoint: &str,
    resolver: Arc<nxa_server::server::ProfileResolver>,
) -> (u16, PathBuf, PathBuf) {
    spawn_configured_with_mode_and_profiles(
        control,
        endpoint,
        None,
        None,
        None,
        false,
        Some(resolver),
    )
}

fn spawn_configured_with_mode(
    control: Arc<ExtensionControl>,
    endpoint: &str,
    store: Option<nxa_runtime::SessionStoreHandle>,
    bindings_dir: Option<PathBuf>,
    limits: Option<nxa_core::Limits>,
    development: bool,
) -> (u16, PathBuf, PathBuf) {
    spawn_configured_with_mode_and_profiles(
        control,
        endpoint,
        store,
        bindings_dir,
        limits,
        development,
        None,
    )
}

fn spawn_configured_with_mode_and_profiles(
    control: Arc<ExtensionControl>,
    endpoint: &str,
    store: Option<nxa_runtime::SessionStoreHandle>,
    bindings_dir: Option<PathBuf>,
    limits: Option<nxa_core::Limits>,
    development: bool,
    resolver: Option<Arc<nxa_server::server::ProfileResolver>>,
) -> (u16, PathBuf, PathBuf) {
    let root = temp("workspace");
    let a = temp("project-a");
    let b = temp("project-b");
    let mut catalog = ProjectCatalog::default();
    catalog.add("alpha", &a).expect("project a");
    catalog.add("beta", &b).expect("project b");
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binds");
    let port = listener.local_addr().expect("addr").port();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("runtime");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(configured(endpoint), None);
    if let Some(limits) = limits {
        server.set_limits(limits).expect("limits");
    }
    let mode = if development {
        nxa_server::ToolsMode::Development { root: root.clone() }
    } else {
        nxa_server::ToolsMode::RealFiles { root: root.clone() }
    };
    server.set_tools_mode(mode).expect("tools");
    server.set_projects(catalog, None);
    server.set_auth_token(BEARER).expect("bearer");
    if let Some(store) = store {
        server.set_session_store(store);
    }
    if let Some(bindings) = bindings_dir {
        server
            .load_session_projects(&bindings)
            .expect("session project bindings load");
    }
    server.set_extension_control(control);
    if let Some(resolver) = resolver {
        server.set_extension_profiles(resolver);
    }
    let server = Arc::new(server);
    std::thread::spawn(move || {
        std::mem::forget(runtime);
        for stream in listener.incoming().flatten() {
            let server = Arc::clone(&server);
            std::thread::spawn(move || server.handle_connection(stream));
        }
    });
    (port, a, b)
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_extension_finalized(
    port: u16,
    session: &str,
    run: &str,
    token: &str,
    installation: &str,
) -> Value {
    let path = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, snapshot) =
            extension_request(port, "GET", &path, token, installation, None, None);
        assert_eq!(status, 200, "{snapshot}");
        if snapshot["lifecycle"] == "finalized" {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "extension run never finalized: {snapshot}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_bearer_finalized(port: u16, session: &str, run: &str) -> Value {
    let path = format!("/sessions/{session}/snapshot?run={run}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, snapshot) = bearer_request(port, "GET", &path, None);
        assert_eq!(status, 200, "{snapshot}");
        if snapshot["lifecycle"] == "finalized" {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "bearer run never finalized: {snapshot}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn assert_no_secret(bytes: &[u8], token: &str, installation: &str) {
    let text = String::from_utf8_lossy(bytes);
    assert!(!text.contains(token), "grant token was echoed: {text}");
    assert!(
        !text.contains(installation),
        "installation was echoed: {text}"
    );
    assert!(!text.contains(BEARER), "operator bearer was echoed: {text}");
    assert!(
        !text.contains("project-1"),
        "project metadata leaked: {text}"
    );
    assert!(
        !text.contains("project-2"),
        "foreign project leaked: {text}"
    );
    assert!(
        !text.contains("endpoint"),
        "provider endpoint leaked: {text}"
    );
    assert!(
        !text.contains("credential"),
        "credential metadata leaked: {text}"
    );
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        assert!(!text.contains(&home), "resolved credential leaked: {text}");
    }
}

fn sse_events(body: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(body)
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).expect("SSE event is JSON"))
        .collect()
}

#[cfg(unix)]
fn assert_scoped_explicit_restore(
    control: &Arc<ExtensionControl>,
    base: &str,
    mock: &Mock,
    store: nxa_runtime::SessionStoreHandle,
    bindings_dir: Option<PathBuf>,
    saved: &str,
) {
    let token = issue_grant(
        control,
        "planner",
        "project-1",
        1,
        all_operations(),
        2,
        1,
        50_000,
    );
    let wrong_project = issue_grant(
        control,
        "planner-two",
        "project-2",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let no_restore = issue_grant(
        control,
        "planner-three",
        "project-1",
        1,
        all_operations()
            .into_iter()
            .filter(|operation| *operation != Operation::SessionRestore),
        1,
        1,
        50_000,
    );
    let (port, _, _) =
        spawn_with_store_and_bindings(Arc::clone(control), base, Some(store), bindings_dir);
    let restore_path = format!("/extensions/v1/sessions/{saved}/restore");
    assert_eq!(
        extension_request(
            port,
            "POST",
            &restore_path,
            &no_restore,
            INSTALLATION,
            Some("restore-denied"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &restore_path,
            &wrong_project,
            INSTALLATION,
            Some("restore-wrong-project"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/missing-session-row/restore",
            &token,
            INSTALLATION,
            Some("restore-missing"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        403
    );
    let (status, raw) = request_bytes(
        port,
        "POST",
        &restore_path,
        &extension_headers(&token, INSTALLATION, Some("restore-1")),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    assert_no_secret(&raw, &token, INSTALLATION);
    let restored = parse(&raw);
    assert_eq!(restored["session"], saved);
    assert_eq!(restored["restored"], true);
    assert_eq!(
        restored["execution"],
        json!({"backend":"local", "permission_mode":"strict"})
    );
    let (status, replay) = request_bytes(
        port,
        "POST",
        &restore_path,
        &extension_headers(&token, INSTALLATION, Some("restore-1")),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(parse(&replay), restored);
    assert_eq!(
        extension_request(
            port,
            "POST",
            &restore_path,
            &token,
            INSTALLATION,
            Some("restore-1"),
            Some(r#"{"provider":"other","model":"m"}"#),
        )
        .0,
        409
    );
    // A new restore operation against the now-live session is refused without
    // replacing the owned runtime or consuming another scope binding.
    let (status, live) = request_bytes(
        port,
        "POST",
        &restore_path,
        &extension_headers(&token, INSTALLATION, Some("restore-live")),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 409, "{}", String::from_utf8_lossy(&live));
    assert_no_secret(&live, &token, INSTALLATION);

    let runs = format!("/extensions/v1/sessions/{saved}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("restored-submit"),
        Some(r#"{"input":"continue explicitly"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, saved, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}

struct LiveSse {
    stream: TcpStream,
    buffered: Vec<u8>,
    raw: Vec<u8>,
}

impl LiveSse {
    fn next_event(&mut self) -> Value {
        loop {
            if let Some(index) = self
                .buffered
                .windows(2)
                .position(|window| window == b"\n\n")
            {
                let frame: Vec<u8> = self.buffered.drain(..index + 2).collect();
                for line in String::from_utf8_lossy(&frame[..index]).lines() {
                    if let Some(payload) = line.strip_prefix("data: ") {
                        return serde_json::from_str(payload).expect("SSE event is JSON");
                    }
                }
                continue;
            }
            let mut chunk = [0u8; 4096];
            let read = self.stream.read(&mut chunk).expect("reads SSE");
            assert!(read > 0, "SSE ended before the terminal event");
            self.raw.extend_from_slice(&chunk[..read]);
            self.buffered.extend_from_slice(&chunk[..read]);
        }
    }
}

fn open_sse(port: u16, path: &str, headers: &[(String, String)]) -> LiveSse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("SSE connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("SSE timeout");
    let mut request = format!("GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .expect("SSE request writes");
    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(index) = response.windows(4).position(|window| window == b"\r\n\r\n") {
            break index;
        }
        let read = stream.read(&mut chunk).expect("reads SSE headers");
        assert!(read > 0, "SSE closed before response headers");
        response.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&response[..header_end]);
    let status: u16 = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
        .expect("SSE status");
    assert_eq!(status, 200, "SSE attach refused: {head}");
    assert!(
        head.to_ascii_lowercase().contains("text/event-stream"),
        "unexpected SSE headers: {head}"
    );
    let remainder = response[header_end + 4..].to_vec();
    LiveSse {
        stream,
        raw: remainder.clone(),
        buffered: remainder,
    }
}

fn drain_sse_to_terminal(sse: &mut LiveSse, mut events: Vec<Value>) -> Vec<Value> {
    loop {
        let event = sse.next_event();
        let terminal = event["terminal"].as_bool() == Some(true);
        events.push(event);
        if terminal {
            return events;
        }
    }
}

fn allowed_projection_kind(kind: &str, lifecycle: bool) -> bool {
    matches!(
        kind,
        "run.started" | "usage.updated" | "context.reduced" | "approval.required" | "run.finished"
    ) || (lifecycle
        && matches!(
            kind,
            "model.started"
                | "model.finished"
                | "model.retrying"
                | "model.discarded"
                | "tool.started"
                | "tool.finished"
                | "task.delivered"
                | "run.steered"
        ))
}

enum ProjectionCase {
    Ordinary,
    Lifecycle,
    Revoke,
}

fn independent_projection_with_operator_sse(case: ProjectionCase) {
    use std::sync::atomic::AtomicUsize;

    let lifecycle = matches!(case, ProjectionCase::Lifecycle);
    let gate = AtomicUsize::new(0);
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        if gate.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
        }
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let operations: Vec<Operation> = if lifecycle {
        vec![
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunObserve,
            Operation::RunLifecycle,
        ]
    } else {
        all_operations().into_iter().collect()
    };
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        operations,
        1,
        if lifecycle { 2 } else { 1 },
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    let plain_headers = extension_headers(&token, INSTALLATION, None);
    if lifecycle {
        let (status, bytes) = request_bytes(
            port,
            "GET",
            "/extensions/v1/capabilities",
            &plain_headers,
            None,
        );
        let capabilities = parse(&bytes);
        assert_eq!(status, 200, "{capabilities}");
        assert!(capabilities.get("independent_observation").is_none());
        assert!(
            capabilities["features"]
                .as_array()
                .expect("features")
                .contains(&json!("run.lifecycle.v1"))
        );
    }

    let mut independent_headers = plain_headers.clone();
    independent_headers.push(("x-nxa-observation".to_owned(), "independent-v1".to_owned()));
    let (status, bytes) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &independent_headers,
        None,
    );
    let capabilities = parse(&bytes);
    assert_eq!(status, 200, "{capabilities}");
    assert_eq!(
        capabilities["independent_observation"],
        json!(true),
        "{capabilities}"
    );

    let tag = if lifecycle {
        "lifecycle"
    } else {
        "independent"
    };
    let create_op = format!("create-{tag}-observation");
    let submit_op = format!("submit-{tag}-observation");
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some(create_op.as_str()),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session").to_owned();
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some(submit_op.as_str()),
        Some(r#"{"input":"private prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("provider reached");

    let scoped_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    let mut projection = open_sse(port, &scoped_path, &independent_headers);
    let first_projection = projection.next_event();
    assert_eq!(
        first_projection["kind"], "run.started",
        "{first_projection}"
    );
    assert_eq!(first_projection["cursor"], 0);
    assert_eq!(first_projection["epoch"], 1);
    assert_eq!(first_projection["session"], session);
    assert_eq!(first_projection["run"], run);

    let operator_path = format!("/sessions/{session}/runs/{run}/events");
    let operator_headers = vec![("authorization".to_owned(), format!("Bearer {BEARER}"))];
    let mut operator = open_sse(port, &operator_path, &operator_headers);
    let first_operator = operator.next_event();
    assert_eq!(first_operator["kind"], "run-started", "{first_operator}");

    if matches!(case, ProjectionCase::Revoke) {
        assert!(control.revoke(&token));
        let mut tail = std::mem::take(&mut projection.buffered);
        projection
            .stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        projection
            .stream
            .read_to_end(&mut tail)
            .expect("revoked subscriber closes before provider release");
        let tail_text = String::from_utf8_lossy(&tail);
        assert!(
            !tail_text.contains("data:"),
            "unexpected delivery: {tail_text}"
        );
        projection.raw.extend_from_slice(&tail);
        assert_no_secret(&projection.raw, &token, INSTALLATION);
        release_tx.send(()).expect("release blocked provider");
        let events = drain_sse_to_terminal(&mut operator, vec![first_operator]);
        let terminal = events.last().expect("operator terminal");
        assert_eq!(terminal["kind"], "run-finished");
        assert_eq!(terminal["terminal"], true);
        assert_eq!(terminal["detail"]["outcome"], "refused", "{terminal}");
        for stream in [&projection, &operator] {
            let text = String::from_utf8_lossy(&stream.raw);
            assert!(!text.contains("mock says hi"));
            assert!(!text.contains("private prompt canary"));
        }
        assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
        return;
    }

    release_tx.send(()).expect("release blocked provider");
    let projection_events = drain_sse_to_terminal(&mut projection, vec![first_projection]);
    let operator_events = drain_sse_to_terminal(&mut operator, vec![first_operator]);

    let terminal = projection_events.last().expect("projection terminal");
    assert_eq!(terminal["kind"], "run.finished");
    assert_eq!(terminal["terminal"], true);
    assert_eq!(terminal["detail"]["outcome"], "completed");
    let kinds: Vec<&str> = projection_events
        .iter()
        .filter_map(|event| event["kind"].as_str())
        .collect();
    if lifecycle {
        assert!(kinds.contains(&"model.started"), "{projection_events:?}");
        assert!(kinds.contains(&"model.finished"), "{projection_events:?}");
    }
    for (index, event) in projection_events.iter().enumerate() {
        assert_eq!(event["cursor"], index);
        assert_eq!(event["session"], session);
        assert_eq!(event["run"], run);
        assert_eq!(event["terminal"], index + 1 == projection_events.len());
        let kind = event["kind"].as_str().expect("projection kind");
        assert!(
            allowed_projection_kind(kind, lifecycle),
            "unexpected projection kind {event}"
        );
        if lifecycle
            && matches!(
                kind,
                "model.started" | "model.finished" | "model.retrying" | "model.discarded"
            )
        {
            let detail = event["detail"].as_object().expect("lifecycle detail");
            assert_eq!(
                detail.len(),
                1,
                "model lifecycle detail must be opaque: {event}"
            );
            assert!(
                detail
                    .get("turn")
                    .and_then(Value::as_str)
                    .is_some_and(|turn| !turn.is_empty()),
                "missing opaque turn: {event}"
            );
        }
    }
    let projection_text = String::from_utf8_lossy(&projection.raw);
    assert!(!projection_text.contains("private prompt canary"));
    assert!(!projection_text.contains("mock says hi"));
    assert_no_secret(&projection.raw, &token, INSTALLATION);

    let operator_terminal = operator_events.last().expect("operator terminal");
    assert_eq!(operator_terminal["kind"], "run-finished");
    assert_eq!(operator_terminal["terminal"], true);
    assert_eq!(operator_terminal["detail"]["outcome"], "completed");
    let operator_text: Vec<&str> = operator_events
        .iter()
        .filter(|event| event["kind"] == "assistant-text")
        .filter_map(|event| event["detail"]["text"].as_str())
        .collect();
    assert_eq!(operator_text, ["mock says hi"]);
    assert!(
        String::from_utf8_lossy(&operator.raw).contains("mock says hi"),
        "operator stream omitted full model output"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    drop(projection);
    drop(operator);
    let (status, raw) = request_bytes(port, "GET", &scoped_path, &independent_headers, None);
    assert_eq!(
        status,
        409,
        "repeated independent observation must be refused: {}",
        String::from_utf8_lossy(&raw)
    );
    assert_no_secret(&raw, &token, INSTALLATION);

    if !lifecycle {
        return;
    }

    // The lifecycle grant does not enable lifecycle kinds on the legacy scoped
    // stream; only the independent-v1 opt-in selects that projection.
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-lifecycle-legacy"),
        Some(r#"{"input":"legacy prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let legacy_run = submitted["run"].as_str().expect("legacy run");
    let legacy_path = format!("/extensions/v1/sessions/{session}/runs/{legacy_run}/events");
    let mut legacy = open_sse(port, &legacy_path, &plain_headers);
    let first_legacy = legacy.next_event();
    assert_eq!(first_legacy["kind"], "run.started");
    let legacy_events = drain_sse_to_terminal(&mut legacy, vec![first_legacy]);
    assert_eq!(legacy_events.last().unwrap()["kind"], "run.finished");
    for event in &legacy_events {
        assert!(
            allowed_projection_kind(event["kind"].as_str().unwrap_or_default(), false),
            "legacy scoped stream exposed lifecycle kind: {event}"
        );
    }
    let legacy_text = String::from_utf8_lossy(&legacy.raw);
    assert!(!legacy_text.contains("legacy prompt canary"));
    assert!(!legacy_text.contains("mock says hi"));
    assert_no_secret(&legacy.raw, &token, INSTALLATION);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
}
