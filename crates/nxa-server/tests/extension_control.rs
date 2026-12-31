#![forbid(unsafe_code)]

//! Experimental scoped-control adapter over real HTTP, runtime and loopback
//! provider. The binary does not install this registry; tests are its only
//! caller until the security review gate is recorded.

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

#[test]
fn scoped_observation_streams_allowlisted_events_and_requires_feature() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let observer = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let no_observe = issue_grant(
        &control,
        "planner-two",
        "project-2",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunCancel,
            Operation::RunSnapshot,
        ],
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    // A grant without `run.observe` advertises no such feature and cannot
    // attach to the event stream, even for its own live session.
    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&no_observe, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        !parse(&raw)["features"]
            .as_array()
            .expect("features")
            .contains(&json!("run.observe"))
    );
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &no_observe,
        INSTALLATION,
        Some("create-limited"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let limited_session = created["session"].as_str().expect("session");
    let limited_runs = format!("/extensions/v1/sessions/{limited_session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &limited_runs,
        &no_observe,
        INSTALLATION,
        Some("submit-limited"),
        Some(r#"{"input":"private prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let limited_run = submitted["run"].as_str().expect("run");
    let limited_events =
        format!("/extensions/v1/sessions/{limited_session}/runs/{limited_run}/events");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &limited_events,
        &extension_headers(&no_observe, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &no_observe, INSTALLATION);

    // Another grant cannot observe a session it does not own even with the
    // feature present.
    let (status, raw) = request_bytes(
        port,
        "GET",
        &limited_events,
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &observer, INSTALLATION);

    // The owning grant receives only allowlisted projected events with
    // contiguous cursors and a terminal event; raw prompt and model text are
    // absent.
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &observer,
        INSTALLATION,
        Some("create-observer"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &observer,
        INSTALLATION,
        Some("submit-observer"),
        Some(r#"{"input":"private prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let events_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    let (status, body) = request_bytes(
        port,
        "GET",
        &events_path,
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_no_secret(&body, &observer, INSTALLATION);
    let text = String::from_utf8_lossy(&body);
    assert!(!text.contains("private prompt canary"));
    assert!(!text.contains("mock says hi"));
    let events = sse_events(&body);
    assert!(events.len() >= 2, "{text}");
    assert_eq!(events[0]["kind"], "run.started");
    assert_eq!(events[0]["cursor"], 0);
    assert_eq!(events[0]["epoch"], 1);
    assert_eq!(events[0]["session"], session);
    assert_eq!(events[0]["run"], run);
    let terminal = events.last().expect("terminal");
    assert_eq!(terminal["kind"], "run.finished");
    assert_eq!(terminal["terminal"], true);
    assert_eq!(terminal["detail"]["outcome"], "completed");
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["cursor"], index);
        assert_eq!(event["session"], session);
        assert_eq!(event["run"], run);
        assert!(
            matches!(
                event["kind"].as_str(),
                Some(
                    "run.started"
                        | "usage.updated"
                        | "context.reduced"
                        | "approval.required"
                        | "run.finished"
                )
            ),
            "unexpected projection kind {event}"
        );
        assert_eq!(event["terminal"], index + 1 == events.len());
    }

    // A consumed run cannot be observed a second time by either interface;
    // the refusal is explicit instead of an indefinite stream.
    let (status, raw) = request_bytes(
        port,
        "GET",
        &events_path,
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 409);
    assert_no_secret(&raw, &observer, INSTALLATION);
    let legacy_events = format!("/sessions/{session}/runs/{run}/events");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &legacy_events,
        &[("authorization".to_owned(), format!("Bearer {BEARER}"))],
        None,
    );
    assert_eq!(status, 409);
    assert_no_secret(&raw, &observer, INSTALLATION);

    // Query ambiguity, operator bearer credentials and unknown runs are
    // refused without echoing secrets.
    let (status, _) = request_bytes(
        port,
        "GET",
        &format!("{events_path}?cursor=0"),
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 400);
    let mut bearer_headers = extension_headers(&observer, INSTALLATION, None);
    bearer_headers.push(("authorization".to_owned(), format!("Bearer {BEARER}")));
    let (status, raw) = request_bytes(port, "GET", &events_path, &bearer_headers, None);
    assert_eq!(status, 403);
    assert_no_secret(&raw, &observer, INSTALLATION);
    let missing = format!("/extensions/v1/sessions/{session}/runs/missing-run/events");
    assert_eq!(
        extension_request(port, "GET", &missing, &observer, INSTALLATION, None, None,).0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
}

#[test]
fn scoped_observation_stops_after_revocation_before_terminal_delivery() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-revoke"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-revoke"),
        Some(r#"{"input":"gated prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let events_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let request = format!(
        "GET {events_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-nxa-grant: {token}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).expect("writes");
    let mut received = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let count = stream.read(&mut chunk).expect("reads stream");
        assert!(count > 0, "stream closed before run.started");
        received.extend_from_slice(&chunk[..count]);
        if String::from_utf8_lossy(&received).contains("run.started") {
            break;
        }
    }
    let received_text = String::from_utf8_lossy(&received);
    assert!(received_text.contains("200 OK"), "{received_text}");
    assert!(received_text.contains("run.started"), "{received_text}");
    assert!(!received_text.contains("mock says hi"));
    assert!(!received_text.contains("gated prompt canary"));
    assert!(control.revoke(&token));
    release_tx.send(()).expect("release provider");
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => received.extend_from_slice(&chunk[..count]),
            Err(error) => panic!("stream failed after revoke: {error}"),
        }
    }
    let final_text = String::from_utf8_lossy(&received);
    assert!(
        !final_text.contains("run.finished"),
        "terminal delivered after revocation: {final_text}"
    );
    assert!(!final_text.contains("mock says hi"));
    assert!(!final_text.contains("gated prompt canary"));
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}

#[test]
fn scoped_queue_steer_usage_and_revocation_match_legacy_effects() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let blocked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        if blocked.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
        }
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-motion"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-first"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let first_run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Steering is accepted only through its advertised operation and does
    // not spend a second run slot or dispatch provider work.
    let steer_body = format!(
        r#"{{"input":"steer now","delivery":"steer","submission_id":"steer-1","run":"{first_run}"}}"#
    );
    let (status, steering) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("steer-op"),
        Some(&steer_body),
    );
    assert_eq!(status, 202, "{steering}");
    assert_eq!(steering["reply"], "steering");
    assert_eq!(steering["id"], "steer-1");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Queue delivery reserves the second run slot immediately and replays
    // the retained response for the same operation id.
    let queue_body = r#"{"input":"queued task","delivery":"queue","submission_id":"queue-1"}"#;
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-op"),
        Some(queue_body),
    );
    assert_eq!(status, 202, "{queued}");
    assert_eq!(queued["reply"], "queued");
    assert_eq!(queued["id"], "queue-1");
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-op"),
        Some(queue_body),
    );
    assert_eq!(status, 202);
    assert_eq!(replay, queued);
    let (status, alias) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-op-alias"),
        Some(queue_body),
    );
    assert_eq!(
        status, 409,
        "a different operation identity must not alias a queued submission: {alias}"
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            &token,
            INSTALLATION,
            Some("queue-op"),
            Some(r#"{"input":"changed","delivery":"queue","submission_id":"queue-1"}"#),
        )
        .0,
        409
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            &token,
            INSTALLATION,
            Some("submit-third"),
            Some(r#"{"input":"third"}"#),
        )
        .0,
        429
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Attach the projected observation stream while the first run is still
    // active, before releasing the provider and before later runs can replace
    // Runtime's single retained snapshot.
    let events_path = format!("/extensions/v1/sessions/{session}/runs/{first_run}/events");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let raw_request = format!(
        "GET {events_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-nxa-grant: {token}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
    );
    stream.write_all(raw_request.as_bytes()).expect("writes");
    let mut received = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let count = stream.read(&mut chunk).expect("reads stream");
        assert!(count > 0, "stream closed before run.started");
        received.extend_from_slice(&chunk[..count]);
        if String::from_utf8_lossy(&received).contains("run.started") {
            break;
        }
    }
    assert!(String::from_utf8_lossy(&received).contains("200 OK"));
    release_tx.send(()).expect("release provider");
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => received.extend_from_slice(&chunk[..count]),
            Err(error) => panic!("observation stream failed: {error}"),
        }
    }
    let separator = received
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("SSE headers");
    let events = sse_events(&received[separator + 4..]);
    let usage = events
        .iter()
        .find(|event| event["kind"] == "usage.updated")
        .expect("usage observation");
    assert!(matches!(
        usage["detail"]["finality"].as_str(),
        Some("provisional" | "final")
    ));
    assert!(usage["detail"].get("input").is_some());
    assert!(usage["detail"].get("output").is_some());
    assert_eq!(events.last().expect("terminal")["kind"], "run.finished");
    assert_eq!(
        events.last().expect("terminal")["detail"]["outcome"],
        "completed"
    );

    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 2
    }));
    // A trusted old peer can still observe the session inbox and the queued
    // follow-up's terminal snapshot. An unconsumed scoped steer expires and
    // never creates a writable/unquotaed follow-up run.
    let (status, inbox) = bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
    assert_eq!(status, 200, "{inbox}");
    let recent = inbox["recent"].as_array().expect("recent");
    assert!(
        recent.iter().all(|entry| entry["id"] != "steer-1"),
        "unconsumed steer must not start: {inbox}"
    );
    let queued_run = recent
        .iter()
        .find(|entry| entry["id"] == "queue-1")
        .and_then(|entry| entry["run"].as_str())
        .expect("queued follow-up started")
        .to_owned();
    let latest = wait_bearer_finalized(port, session, &queued_run);
    assert_eq!(latest["outcome"], "completed");
}

#[test]
fn scoped_profile_resolver_freezes_queued_scope_against_later_denial() {
    use nxa_extensions::profiles::{
        ExternalProfile, ProfileLimits, ProfileSelection, resolve_profile,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    let blocked = Arc::new(AtomicUsize::new(0));
    let gate = Arc::clone(&blocked);
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        if gate.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
        }
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let resolver_calls = Arc::new(AtomicUsize::new(0));
    let calls = resolver_calls.clone();
    let allow = Arc::new(AtomicBool::new(true));
    let resolver_allow = allow.clone();
    let host = ProfileLimits {
        read_only: false,
        delegate: false,
        allowed_models: BTreeSet::from(["m".to_owned()]),
        allowed_tools: BTreeSet::new(),
    };
    let caller = host.clone();
    let resolver: Arc<nxa_server::server::ProfileResolver> =
        Arc::new(move |view, profile, model| {
            calls.fetch_add(1, Ordering::SeqCst);
            if !resolver_allow.load(Ordering::SeqCst)
                || profile != "extension"
                || model != "m"
                || !view.models.iter().any(|allowed| allowed == model)
            {
                return None;
            }
            resolve_profile(
                ProfileSelection::External(ExternalProfile {
                    id: profile.to_owned(),
                    read_only: true,
                    delegate: false,
                    tools: Vec::new(),
                    model: Some(model.to_owned()),
                }),
                &host,
                &caller,
                model,
            )
            .ok()
        });
    let (port, _, _) = spawn_with_profiles(Arc::clone(&control), &base, resolver);

    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-profile-queue"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-profile-first"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("first provider reached");
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 1);

    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-profile-scope"),
        Some(r#"{"input":"queued task","delivery":"queue","submission_id":"profile-queue"}"#),
    );
    assert_eq!(status, 202, "{queued}");
    assert_eq!(queued["reply"], "queued");
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 2);

    // The accepted queue scope retains its resolved profile. A later resolver
    // denial must not re-resolve or withdraw the already-queued prompt.
    allow.store(false, Ordering::SeqCst);
    release_tx.send(()).expect("release first provider");
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 2
    }));
    let deadline = Instant::now() + Duration::from_secs(5);
    let queued_run = loop {
        let (status, inbox) =
            bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
        assert_eq!(status, 200, "{inbox}");
        if let Some(run) = inbox["recent"]
            .as_array()
            .expect("recent")
            .iter()
            .find(|entry| entry["id"] == "profile-queue")
            .and_then(|entry| entry["run"].as_str())
        {
            break run.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "queued run did not start: {inbox}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(
        resolver_calls.load(Ordering::SeqCst),
        2,
        "queued run must not re-resolve its frozen profile"
    );
    let queued_receipt = control
        .inspect_operation(
            &OperationScope {
                principal: "planner".into(),
                installation: INSTALLATION.into(),
                generation: 1,
            },
            "queue-profile-scope",
        )
        .expect("queued receipt");
    assert_eq!(
        queued_receipt.state,
        ReceiptInspection::Finished { status: 202 }
    );
    assert_eq!(
        queued_receipt.correlation.run.as_deref(),
        Some(queued_run.as_str()),
        "a queued 202 receipt records its eventually minted run"
    );
    assert_eq!(
        wait_bearer_finalized(port, session, &queued_run)["outcome"],
        "completed"
    );
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 2);
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-profile-scope"),
        Some(r#"{"input":"queued task","delivery":"queue","submission_id":"profile-queue"}"#),
    );
    assert_eq!(status, 202, "{replay}");
    assert_eq!(replay, queued);
    assert_eq!(
        resolver_calls.load(Ordering::SeqCst),
        2,
        "replaying a recorded operation must not resolve a withdrawn profile"
    );

    let (status, denied) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-profile-later-denial"),
        Some(r#"{"input":"later selection"}"#),
    );
    assert_eq!(status, 403, "{denied}");
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 3);
}

#[test]
fn scoped_unconsumed_steer_never_starts_a_follow_up_run() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunSteer,
            Operation::RunSnapshot,
            Operation::RunObserve,
        ],
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-steer-only"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-steer-only"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let steer_body = format!(
        r#"{{"input":"unconsumed steer","delivery":"steer","submission_id":"steer-only","run":"{run}"}}"#
    );
    let (status, steering) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("steer-only-op"),
        Some(&steer_body),
    );
    assert_eq!(status, 202, "{steering}");
    release_tx.send(()).expect("release provider");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    // The inbox watcher settles unconsumed steering after terminal publication.
    let deadline = Instant::now() + Duration::from_secs(5);
    let path = format!("/sessions/{session}/inbox");
    loop {
        let (status, inbox) = bearer_request(port, "GET", &path, None);
        assert_eq!(status, 200, "{inbox}");
        assert!(inbox["active_run"].is_null(), "{inbox}");
        assert!(
            inbox["recent"].as_array().is_some_and(Vec::is_empty),
            "{inbox}"
        );
        let items = inbox["items"].as_array().expect("inbox items");
        if items.is_empty() {
            break;
        }
        assert_eq!(items.len(), 1, "{inbox}");
        assert_eq!(items[0]["id"], "steer-only", "{inbox}");
        assert!(Instant::now() < deadline, "steer did not expire: {inbox}");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}

#[test]
fn revoking_a_grant_withdraws_its_queued_follow_up() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-revoke-queue"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            &token,
            INSTALLATION,
            Some("submit-revoke-1"),
            Some(r#"{"input":"first"}"#),
        )
        .0,
        201
    );
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-revoke"),
        Some(r#"{"input":"must not run","delivery":"queue","submission_id":"queue-revoke"}"#),
    );
    assert_eq!(status, 202, "{queued}");
    assert!(control.revoke(&token));
    release_tx.send(()).expect("release provider");
    let mut last_inbox = Value::Null;
    let withdrawn = wait_until(Duration::from_secs(5), || {
        let (status, inbox) =
            bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
        last_inbox = inbox.clone();
        status == 200 && inbox["items"].as_array().is_some_and(Vec::is_empty)
    });
    assert!(
        withdrawn,
        "queued extension prompt was not withdrawn: {last_inbox}"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    let inspection = control.inspect(&token).expect("revoked inspection");
    assert!(inspection.revoked);
    assert_eq!(inspection.accepted_runs, 2);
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

#[cfg(unix)]
#[test]
fn scoped_explicit_restore_requires_binding_and_restores_owned_session() {
    use nxa_core::{STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore};

    let saved = "saved-session-one";
    let store_root = temp("restore-v6-store").join("sessions");
    let mut writer = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("v6 store opens")
    .for_project("project-1")
    .expect("project-1 scope");
    let id = SessionId::new(saved).unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                id.clone(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                "extension",
            )
            .unwrap(),
        )
        .expect("saved session");
    writer.close_session(&id);
    drop(writer);
    let store = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("v6 store reopens");
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    assert_scoped_explicit_restore(
        &control,
        &base,
        &mock,
        nxa_runtime::SessionStoreHandle::new(Box::new(store)),
        None,
        saved,
    );
}

#[test]
fn two_scoped_clients_and_a_legacy_peer_coexist_without_cross_access() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let first = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let second = control
        .issue(GrantSpec {
            principal: "planner-two".into(),
            installation: OTHER_INSTALLATION.into(),
            generation: 1,
            project: "project-2".into(),
            models: vec!["m".into()],
            operations: all_operations().into_iter().collect(),
            max_sessions: 1,
            max_runs: 1,
            expires_ms: 50_000,
        })
        .expect("second grant issues");
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    let (status, legacy_created) = bearer_request(
        port,
        "POST",
        "/sessions",
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{legacy_created}");
    let legacy_session = legacy_created["session"].as_str().expect("legacy session");
    let (status, legacy_submitted) = bearer_request(
        port,
        "POST",
        &format!("/sessions/{legacy_session}/runs"),
        Some(r#"{"input":"legacy task","mode":"read_only"}"#),
    );
    assert_eq!(status, 201, "{legacy_submitted}");
    let legacy_run = legacy_submitted["run"].as_str().expect("legacy run");
    let legacy_snapshot = wait_bearer_finalized(port, legacy_session, legacy_run);
    assert_eq!(legacy_snapshot["outcome"], "completed");

    // Recreate two independently owned scoped sessions and run them while the
    // legacy peer remains active on the same server.
    let (status, first_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &first,
        INSTALLATION,
        Some("create-first-run"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{first_created}");
    let session_a = first_created["session"].as_str().expect("session a");
    let (status, second_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &second,
        OTHER_INSTALLATION,
        Some("create-second-run"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{second_created}");
    let session_b = second_created["session"].as_str().expect("session b");
    let (status, first_submitted) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session_a}/runs"),
        &first,
        INSTALLATION,
        Some("submit-first"),
        Some(r#"{"input":"first client"}"#),
    );
    assert_eq!(status, 201, "{first_submitted}");
    let run_a = first_submitted["run"].as_str().expect("run a");
    let (status, second_submitted) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session_b}/runs"),
        &second,
        OTHER_INSTALLATION,
        Some("submit-second"),
        Some(r#"{"input":"second client"}"#),
    );
    assert_eq!(status, 201, "{second_submitted}");
    let run_b = second_submitted["run"].as_str().expect("run b");
    assert_eq!(
        wait_extension_finalized(port, session_a, run_a, &first, INSTALLATION)["outcome"],
        "completed"
    );
    assert_eq!(
        wait_extension_finalized(port, session_b, run_b, &second, OTHER_INSTALLATION)["outcome"],
        "completed"
    );
    assert_eq!(
        wait_bearer_finalized(port, session_a, run_a)["outcome"],
        "completed"
    );

    // Neither scoped client can inspect, cancel or observe the other, and
    // discovery never exposes a foreign project.
    let foreign_snapshot = format!("/extensions/v1/sessions/{session_b}/snapshot?run={run_b}");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &foreign_snapshot,
        &extension_headers(&first, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &first, INSTALLATION);
    let foreign_events = format!("/extensions/v1/sessions/{session_b}/runs/{run_b}/events");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &foreign_events,
        &extension_headers(&first, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &first, INSTALLATION);
    assert_eq!(
        extension_request(
            port,
            "POST",
            &format!("/extensions/v1/sessions/{session_a}/runs/{run_a}/cancel"),
            &second,
            OTHER_INSTALLATION,
            Some("foreign-cancel"),
            Some("{}"),
        )
        .0,
        403
    );
    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&second, OTHER_INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &second, OTHER_INSTALLATION);
    assert!(!String::from_utf8_lossy(&raw).contains("first client"));
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 3
    }));
}

#[test]
fn scoped_observation_preserves_legacy_retained_reconnect_state() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-legacy-reconnect"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-legacy-reconnect"),
        Some(r#"{"input":"legacy stream"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let legacy_path = format!("/sessions/{session}/runs/{run}/events");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let request = format!(
        "GET {legacy_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {BEARER}\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).expect("writes");
    // Stop inside the first frame. Closing with unread bytes resets the
    // connection; a clean FIN can let the server write the terminal event
    // successfully before noticing that the legacy reader has gone away.
    let mut received = Vec::new();
    let mut byte = [0u8; 1];
    while !received.ends_with(b"run-started") {
        assert!(received.len() < 4096, "missing run-started in first frame");
        stream.read_exact(&mut byte).expect("reads legacy stream");
        received.push(byte[0]);
    }
    assert_eq!(stream.peek(&mut byte).expect("unread frame suffix"), 1);
    drop(stream);
    release_tx.send(()).expect("release provider");
    let scoped_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    assert!(wait_until(Duration::from_secs(5), || {
        let (status, raw) = request_bytes(
            port,
            "GET",
            &scoped_path,
            &extension_headers(&token, INSTALLATION, None),
            None,
        );
        status == 409
            && String::from_utf8_lossy(&raw).contains("legacy event stream state is retained")
    }));
    let (status, body) = round_trip(
        port,
        &format!(
            "GET {legacy_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {BEARER}\r\n\r\n"
        ),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("run-finished"),
        "legacy reconnect missed terminal: {text}"
    );
    assert!(text.contains("completed"), "{text}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn durable_queue_receipt_records_immediately_minted_run_correlation() {
    use std::os::unix::fs::PermissionsExt;

    let raw = temp("durable-queue");
    std::fs::set_permissions(&raw, std::fs::Permissions::from_mode(0o700)).expect("private ledger");
    let directory = std::fs::canonicalize(raw).expect("canonical ledger");
    let control = Arc::new(ExtensionControl::open(&directory).expect("ledger opens"));
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (base, mock) = serve_mock();
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-durable-queue"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-immediate"),
        Some(r#"{"input":"queue immediately","delivery":"queue","submission_id":"queue-now"}"#),
    );
    assert_eq!(status, 201, "{queued}");
    assert_eq!(queued["reply"], "accepted");
    let run = queued["run"].as_str().expect("run");
    let scope = OperationScope {
        principal: "planner".into(),
        installation: INSTALLATION.into(),
        generation: 1,
    };
    let inspected = control
        .inspect_operation(&scope, "queue-immediate")
        .unwrap();
    assert_eq!(inspected.state, ReceiptInspection::Finished { status: 201 });
    assert_eq!(inspected.correlation.session.as_deref(), Some(session));
    assert_eq!(inspected.correlation.run.as_deref(), Some(run));
    let ledger = std::fs::read_to_string(directory.join("receipts.v1.json")).unwrap();
    assert!(ledger.contains(run));
    assert!(!ledger.contains(&token));
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}

#[test]
fn scoped_discovery_reflects_grant_features_and_hides_private_metadata() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let snapshot_only = issue_grant(
        &control,
        "principal-canary",
        "project-1",
        1,
        [Operation::RunSnapshot],
        1,
        1,
        5_000,
    );
    let create_only = issue_grant(
        &control,
        "planner-two",
        "project-2",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunCancel,
        ],
        1,
        1,
        5_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&snapshot_only, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &snapshot_only, INSTALLATION);
    let text = String::from_utf8_lossy(&raw);
    assert!(
        !text.contains("principal-canary"),
        "principal identity leaked: {text}"
    );
    assert!(!text.contains(&base), "provider endpoint leaked: {text}");
    assert!(
        !text.contains("127.0.0.1"),
        "loopback endpoint leaked: {text}"
    );
    let capabilities = parse(&raw);
    assert_eq!(capabilities["features"], json!(["run.snapshot"]));
    assert_eq!(capabilities["models"], json!(["m"]));
    assert_eq!(
        capabilities["limits"],
        json!({"max_sessions": 1, "max_runs": 1, "accepted_runs": 0})
    );
    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities?unknown=1",
        &extension_headers(&snapshot_only, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 400);
    assert_no_secret(&raw, &snapshot_only, INSTALLATION);

    // Operations absent from the grant are rejected at the adapter before any
    // session, run or provider work occurs.
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            &snapshot_only,
            INSTALLATION,
            Some("create-denied"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs",
            &snapshot_only,
            INSTALLATION,
            Some("submit-denied"),
            Some(r#"{"input":"hello"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs/r/cancel",
            &snapshot_only,
            INSTALLATION,
            Some("cancel-denied"),
            Some("{}"),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs",
            &snapshot_only,
            INSTALLATION,
            Some("queue-denied"),
            Some(r#"{"input":"x","delivery":"queue","submission_id":"q"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs",
            &snapshot_only,
            INSTALLATION,
            Some("steer-denied"),
            Some(r#"{"input":"x","delivery":"steer","submission_id":"s","run":"r"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/restore",
            &snapshot_only,
            INSTALLATION,
            Some("restore-denied"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        403
    );

    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&create_only, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &create_only, INSTALLATION);
    assert_eq!(
        parse(&raw)["features"],
        json!(["session.create", "run.submit", "run.cancel"])
    );
    assert_eq!(
        extension_request(
            port,
            "GET",
            "/extensions/v1/sessions/s/snapshot?run=r",
            &create_only,
            INSTALLATION,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
}

#[test]
fn scoped_adapter_matrix_parity_and_credential_boundaries() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let first = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        1_500,
    );
    let second = issue_grant(
        &control,
        "planner-two",
        "project-2",
        1,
        all_operations(),
        1,
        2,
        1_500,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let other = (second.as_str(), INSTALLATION);

    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(first.as_str(), INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &first, INSTALLATION);
    let capabilities = parse(&raw);
    assert_eq!(
        capabilities
            .as_object()
            .expect("object")
            .keys()
            .collect::<Vec<_>>(),
        [
            "epoch",
            "features",
            "limits",
            "models",
            "protocol",
            "read_only"
        ]
    );
    assert_eq!(capabilities["protocol"]["min"], 1);
    assert_eq!(capabilities["protocol"]["max"], 1);
    assert!(
        capabilities["features"]
            .as_array()
            .expect("features")
            .contains(&json!("run.submit"))
    );
    assert_eq!(capabilities["read_only"], true);
    assert_eq!(capabilities["epoch"], 1);

    // Missing, copied or bearer credentials and unsupported escalation never
    // reach a runtime or leak a diagnostic containing either credential.
    let missing = extension_request(
        port,
        "GET",
        "/extensions/v1/capabilities",
        "",
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(missing.0, 401);
    let wrong = extension_request(
        port,
        "GET",
        "/extensions/v1/capabilities",
        first.as_str(),
        OTHER_INSTALLATION,
        None,
        None,
    );
    assert_eq!(wrong.0, 401);
    {
        let mut headers = extension_headers(first.as_str(), INSTALLATION, None);
        headers.push(("authorization".to_owned(), format!("Bearer {BEARER}")));
        let (status, raw) =
            request_bytes(port, "GET", "/extensions/v1/capabilities", &headers, None);
        assert_eq!(status, 403);
        assert_no_secret(&raw, &first, INSTALLATION);
    }
    let duplicate_header = send_with_headers(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &[
            ("x-nxa-grant".to_owned(), first.clone()),
            ("x-nxa-grant".to_owned(), second.clone()),
            ("x-nxa-installation".to_owned(), INSTALLATION.to_owned()),
        ],
        None,
    );
    assert_eq!(duplicate_header.0, 400);
    let wrong_host = round_trip(
        port,
        &format!(
            "GET /extensions/v1/capabilities HTTP/1.1\r\nhost: evil.test:{port}\r\nx-nxa-grant: {first}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
        ),
    );
    assert_eq!(wrong_host.0, 403);
    assert_no_secret(&wrong_host.1, &first, INSTALLATION);

    // Unsupported routes, approval attempts and admin routes are not reachable
    // through the scoped adapter.
    let approve = "/extensions/v1/sessions/s/runs/r/approve";
    assert_eq!(
        extension_request(
            port,
            "POST",
            approve,
            first.as_str(),
            INSTALLATION,
            Some("op-approve"),
            Some("{}"),
        )
        .0,
        404
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/restore",
            first.as_str(),
            INSTALLATION,
            Some("op-restore"),
            Some("{}"),
        )
        .0,
        400
    );
    let admin_headers = extension_headers(first.as_str(), INSTALLATION, Some("op-admin"));
    let (status, raw) = request_bytes(
        port,
        "POST",
        "/config/providers",
        &admin_headers,
        Some("{}"),
    );
    assert_eq!(status, 401);
    assert_no_secret(&raw, &first, INSTALLATION);
    let (status, _) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        None,
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 400, "mutation requires an operation identity");

    // Allowed model intersection and closed create shape are checked before a
    // session can be constructed.
    for body in [
        r#"{"provider":"mock","model":"other"}"#,
        r#"{"provider":"other","model":"m"}"#,
        r#"{"provider":"mock","model":"m","project":"project-2"}"#,
        r#"{"provider":"mock","model":"m","delegation":true}"#,
        r#"{"provider":"mock"}"#,
        r#"{"provider":"mock","provider":"mock","model":"m"}"#,
        "{\"provider\":\"mock\",\"model\":\"m\"} trailing",
    ] {
        let (status, response) = extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-denied"),
            Some(body),
        );
        assert!(matches!(status, 400 | 403), "{status} {response}");
        assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
    }
    let (status, _) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions?unknown=1",
        first.as_str(),
        INSTALLATION,
        Some("create-query"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 400, "closed mutation routes reject query strings");
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let (status, replay) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(replay, created);
    let (status, reordered) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"model":"m","provider":"mock"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(reordered, created, "normalized digest ignores key order");
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-1"),
            Some(r#"{"provider":"mock","model":"other"}"#),
        )
        .0,
        403,
        "disallowed model is refused before receipt lookup"
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-1"),
            Some(r#"{"provider":"other","model":"m"}"#),
        )
        .0,
        409,
        "changed allowed request conflicts with the retained key"
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-2"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        429,
        "session quota is consumed once per accepted session"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);

    let runs = format!("/extensions/v1/sessions/{session}/runs");
    // The closed submit, queue and steer shapes deny mode, model, attachment,
    // Helper, approval and delivery elevation before dispatch.
    for body in [
        r#"{"input":"hi","mode":"auto"}"#,
        r#"{"input":"hi","delivery":"queue"}"#,
        r#"{"input":"hi","delivery":"steer","run":"r"}"#,
        r#"{"input":"hi","delivery":"steer","submission_id":"s1"}"#,
        r#"{"input":"hi","delivery":"other"}"#,
        r#"{"input":"hi","delivery":"queue","submission_id":"q1","model":"other"}"#,
        r#"{"input":"hi","model":"other"}"#,
        r#"{"input":"hi","provider":"mock"}"#,
        r#"{"input":"hi","allow_helper_edits":true}"#,
        r#"{"input":"hi","attachment_id":"attached"}"#,
        r#"{"input":"hi","approval":"a","call":"c"}"#,
        r#"{"input":"hi","profile":123}"#,
    ] {
        let (status, response) = extension_request(
            port,
            "POST",
            &runs,
            first.as_str(),
            INSTALLATION,
            Some("bad-elevation"),
            Some(body),
        );
        assert_eq!(status, 400, "{response}");
        assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
    }
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-1"),
        Some(r#"{"input":"hello"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-1"),
        Some(r#"{"input":"hello"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(replay, submitted);
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            first.as_str(),
            INSTALLATION,
            Some("submit-1"),
            Some(r#"{"input":"changed"}"#),
        )
        .0,
        409
    );
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 1
    }));
    let extension_snapshot =
        wait_extension_finalized(port, session, run, first.as_str(), INSTALLATION);
    assert_eq!(extension_snapshot["lifecycle"], "finalized");
    assert_eq!(extension_snapshot["outcome"], "completed");
    assert_eq!(extension_snapshot["content_truncated"], false);
    assert_eq!(extension_snapshot["pending_approvals"], json!([]));
    assert_eq!(extension_snapshot["known_outcomes"], json!([]));

    // Compare the scoped read-only run with an equivalent trusted bearer run.
    let (status, trusted) = bearer_request(
        port,
        "POST",
        "/sessions",
        Some(r#"{"provider":"mock","model":"m","project":"project-1"}"#),
    );
    assert_eq!(status, 201, "legacy bearer creation remains available");
    let trusted_session = trusted["session"].as_str().expect("trusted session");
    let trusted_runs = format!("/sessions/{trusted_session}/runs");
    let (status, trusted_submit) = bearer_request(
        port,
        "POST",
        &trusted_runs,
        Some(r#"{"input":"hello","mode":"read_only"}"#),
    );
    assert_eq!(status, 201, "legacy read-only submit remains available");
    let trusted_run = trusted_submit["run"].as_str().expect("trusted run");
    let trusted_snapshot = wait_bearer_finalized(port, trusted_session, trusted_run);
    assert_eq!(
        trusted_snapshot["lifecycle"],
        extension_snapshot["lifecycle"]
    );
    assert_eq!(trusted_snapshot["outcome"], extension_snapshot["outcome"]);
    assert_eq!(
        (trusted_snapshot["pending_approvals"] == json!([])),
        (extension_snapshot["pending_approvals"] == json!([]))
    );
    assert_eq!(
        trusted_snapshot["content_truncated"],
        extension_snapshot["content_truncated"]
    );
    assert_eq!(
        trusted_snapshot["known_outcomes"],
        extension_snapshot["known_outcomes"]
    );
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 2
    }));

    // A second admitted run consumes the remaining quota; a third request is
    // refused before runtime admission and creates no provider call.
    let (status, second_submit) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-2"),
        Some(r#"{"input":"second"}"#),
    );
    assert_eq!(status, 201, "{second_submit}");
    let second_run = second_submit["run"].as_str().expect("second run");
    let second_snapshot =
        wait_extension_finalized(port, session, second_run, first.as_str(), INSTALLATION);
    assert_eq!(second_snapshot["outcome"], "completed");
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 3
    }));
    let (status, exhausted) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-3"),
        Some(r#"{"input":"third"}"#),
    );
    assert_eq!(status, 429, "{exhausted}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 3);

    // A second principal in project-2 owns its own session but cannot inspect
    // or cancel project-1's similar session and run identities.
    let (status, other_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        other.0,
        other.1,
        Some("other-create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{other_created}");
    let other_session = other_created["session"].as_str().expect("other session");
    assert_ne!(other_session, session);
    let snap_path = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    let cancel_path = format!("/extensions/v1/sessions/{session}/runs/{run}/cancel");
    let (status, foreign_snap) =
        extension_request(port, "GET", &snap_path, other.0, other.1, None, Some(""));
    assert_eq!(status, 403, "{foreign_snap}");
    let (status, foreign_cancel) = extension_request(
        port,
        "POST",
        &cancel_path,
        other.0,
        other.1,
        Some("other-cancel-1"),
        Some("{}"),
    );
    assert_eq!(status, 403, "{foreign_cancel}");
    assert_eq!(
        extension_request(
            port,
            "GET",
            &format!("/extensions/v1/sessions/{session}/snapshot?run={second_run}"),
            other.0,
            other.1,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 3);
    let second_snap_path = format!("/extensions/v1/sessions/{session}/snapshot?run={second_run}");
    let (status, own) = extension_request(
        port,
        "GET",
        &second_snap_path,
        first.as_str(),
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(own, second_snapshot);

    // Exact expiry denies the whole scope, including retained receipt replay.
    control.set_now(1_500).unwrap();
    assert_eq!(
        extension_request(
            port,
            "GET",
            "/extensions/v1/capabilities",
            first.as_str(),
            INSTALLATION,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            first.as_str(),
            INSTALLATION,
            Some("submit-1"),
            Some(r#"{"input":"hello"}"#),
        )
        .0,
        403
    );
    control.set_now(1_000).unwrap();

    // Revocation invalidates all subsequent operations and never echoes the
    // revoked token or installation in an error body.
    assert!(control.revoke(&first));
    for (status, raw) in [
        {
            let (status, bytes) = request_bytes(
                port,
                "GET",
                "/extensions/v1/capabilities",
                &extension_headers(first.as_str(), INSTALLATION, None),
                None,
            );
            (status, bytes)
        },
        {
            let (status, bytes) = request_bytes(
                port,
                "POST",
                &runs,
                &extension_headers(first.as_str(), INSTALLATION, Some("submit-1")),
                Some(r#"{"input":"hello"}"#),
            );
            (status, bytes)
        },
        {
            let (status, bytes) = request_bytes(
                port,
                "GET",
                &snap_path,
                &extension_headers(first.as_str(), INSTALLATION, None),
                None,
            );
            (status, bytes)
        },
    ] {
        assert_eq!(status, 401);
        assert_no_secret(&raw, &first, INSTALLATION);
    }
    assert_eq!(mock.hits.load(Ordering::SeqCst), 3);
}

#[test]
fn separate_activation_and_later_generation_do_not_inherit_authority() {
    let (base, mock) = serve_mock();
    let old_control = Arc::new(ExtensionControl::new());
    old_control.set_now(1_000).unwrap();
    let old = issue_grant(
        &old_control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        5_000,
    );
    let (port, _, _) = spawn(Arc::clone(&old_control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &old,
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let old_session = created["session"].as_str().expect("session");

    // A fresh activation ledger never accepts a copied token.
    let restarted = Arc::new(ExtensionControl::new());
    restarted.set_now(1_000).unwrap();
    let (restart_port, _, _) = spawn(Arc::clone(&restarted), &base);
    assert_eq!(
        extension_request(
            restart_port,
            "GET",
            "/extensions/v1/capabilities",
            &old,
            INSTALLATION,
            None,
            None,
        )
        .0,
        401
    );

    // Issuing generation 2 requires an explicit new grant and does not confer
    // ownership of generation 1's session.
    let next = issue_grant(
        &old_control,
        "planner",
        "project-1",
        2,
        all_operations(),
        1,
        1,
        5_000,
    );
    let old_session_path = format!("/extensions/v1/sessions/{old_session}/runs");
    assert_eq!(
        extension_request(
            port,
            "POST",
            &old_session_path,
            &next,
            INSTALLATION,
            Some("gen2-submit-old"),
            Some(r#"{"input":"hello"}"#),
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
    let (status, next_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &next,
        INSTALLATION,
        Some("gen2-create"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{next_created}");
    assert_ne!(next_created["session"], json!(old_session));

    // Legacy saved-session restore is not an extension operation and grants no
    // authority on restart.
    assert_eq!(
        extension_request(
            port,
            "POST",
            &format!("/sessions/{old_session}/restore"),
            &next,
            INSTALLATION,
            Some("restore-attempt"),
            Some("{}"),
        )
        .0,
        401
    );
}

#[cfg(unix)]
#[test]
fn restored_session_with_the_same_id_cannot_inherit_extension_ownership() {
    let store_dir = temp("store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_dir.join("sessions"))
        .expect("private store");
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        5_000,
    );
    let (port, _, _) = spawn_with_store(
        Arc::clone(&control),
        &base,
        Some(nxa_runtime::SessionStoreHandle::new(Box::new(store))),
    );
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-1"),
        Some(r#"{"input":"persist this session"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 1
    }));

    // A trusted client may replace this idle saved session under the same
    // identity with different provider/model bindings. It must not inherit
    // the scoped extension's ownership through the reused session string.
    let restore_path = format!("/sessions/{session}/restore");
    let deadline = Instant::now() + Duration::from_secs(5);
    let restored = loop {
        let (status, restored) = bearer_request(
            port,
            "POST",
            &restore_path,
            Some(r#"{"provider":"mock","model":"other"}"#),
        );
        if status == 200 {
            break restored;
        }
        assert_eq!(status, 409, "{restored}");
        assert!(
            Instant::now() < deadline,
            "completed extension session never became reclaimable: {restored}"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(restored["session"], session);
    let snapshot_path = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    assert_eq!(
        extension_request(
            port,
            "GET",
            &snapshot_path,
            &token,
            INSTALLATION,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            &token,
            INSTALLATION,
            Some("submit-rebound"),
            Some(r#"{"input":"must be refused"}"#),
        )
        .0,
        403
    );
    let (status, next_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-2"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{next_created}");
    assert_ne!(next_created["session"], json!(session));
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn same_settings_legacy_restore_and_foreign_run_steer_drop_extension_access() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let store_dir = temp("same-settings-store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_dir.join("sessions"))
        .expect("private store");
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        3,
        50_000,
    );
    let (port, _, _) = spawn_with_store(
        Arc::clone(&control),
        &base,
        Some(nxa_runtime::SessionStoreHandle::new(Box::new(store))),
    );
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-same-settings"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let scoped_runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &scoped_runs,
        &token,
        INSTALLATION,
        Some("submit-same-settings"),
        Some(r#"{"input":"first extension run"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let extension_run = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("first provider reached");
    release_tx.send(()).expect("release first provider");
    let snapshot = wait_extension_finalized(port, session, &extension_run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");

    // The trusted operator can submit a writable run into the same session.
    // Session ownership must not let the extension steer that foreign run.
    let legacy_runs = format!("/sessions/{session}/runs");
    let (status, operator) = bearer_request(
        port,
        "POST",
        &legacy_runs,
        Some(r#"{"input":"operator run","mode":"auto"}"#),
    );
    assert_eq!(status, 201, "{operator}");
    let operator_run = operator["run"].as_str().expect("operator run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("operator provider reached");
    let foreign_snapshot = format!("/extensions/v1/sessions/{session}/snapshot?run={operator_run}");
    let (status, refused) = extension_request(
        port,
        "GET",
        &foreign_snapshot,
        &token,
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 403, "{refused}");
    let (status, refused) = extension_request(
        port,
        "GET",
        &format!("/extensions/v1/sessions/{session}/runs/{operator_run}/events"),
        &token,
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 403, "{refused}");
    let (status, refused) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session}/runs/{operator_run}/cancel"),
        &token,
        INSTALLATION,
        Some("cancel-foreign"),
        Some("{}"),
    );
    assert_eq!(status, 403, "{refused}");
    let steer = format!(
        r#"{{"input":"injected steering","delivery":"steer","submission_id":"foreign-steer","run":"{operator_run}"}}"#
    );
    let (status, refused) = extension_request(
        port,
        "POST",
        &scoped_runs,
        &token,
        INSTALLATION,
        Some("steer-foreign"),
        Some(&steer),
    );
    assert_eq!(status, 403, "{refused}");
    release_tx.send(()).expect("release operator provider");
    let operator_snapshot = wait_bearer_finalized(port, session, operator_run);
    assert_eq!(operator_snapshot["outcome"], "completed");

    // Reclaiming the idle identical configuration must replace the live
    // instance without preserving the previous extension ownership stamp.
    let restore_path = format!("/sessions/{session}/restore");
    let deadline = Instant::now() + Duration::from_secs(5);
    let restored = loop {
        let (status, restored) = bearer_request(
            port,
            "POST",
            &restore_path,
            Some(r#"{"provider":"mock","model":"m","delegation":false}"#),
        );
        if status == 200 {
            break restored;
        }
        assert_eq!(status, 409, "{restored}");
        assert!(
            Instant::now() < deadline,
            "completed extension session never became reclaimable: {restored}"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(restored["session"], session);
    let snapshot_path = format!("/extensions/v1/sessions/{session}/snapshot?run={extension_run}");
    assert_eq!(
        extension_request(
            port,
            "GET",
            &snapshot_path,
            &token,
            INSTALLATION,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &scoped_runs,
            &token,
            INSTALLATION,
            Some("submit-after-same-settings"),
            Some(r#"{"input":"must be refused"}"#),
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
}

#[test]
fn scoped_snapshot_and_events_do_not_distinguish_foreign_from_unknown_runs() {
    let (base, _mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-oracle"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let legacy_runs = format!("/sessions/{session}/runs");
    let (status, operator) = bearer_request(
        port,
        "POST",
        &legacy_runs,
        Some(r#"{"input":"operator run","mode":"auto"}"#),
    );
    assert_eq!(status, 201, "{operator}");
    let foreign_run = operator["run"].as_str().expect("operator run");
    assert_eq!(
        wait_bearer_finalized(port, session, foreign_run)["outcome"],
        "completed"
    );

    let headers = extension_headers(&token, INSTALLATION, None);
    let foreign_snapshot = format!("/extensions/v1/sessions/{session}/snapshot?run={foreign_run}");
    let unknown_snapshot = format!("/extensions/v1/sessions/{session}/snapshot?run=missing-run");
    let foreign_snapshot = request_bytes(port, "GET", &foreign_snapshot, &headers, None);
    let unknown_snapshot = request_bytes(port, "GET", &unknown_snapshot, &headers, None);
    assert_eq!(
        foreign_snapshot.0,
        403,
        "{}",
        String::from_utf8_lossy(&foreign_snapshot.1)
    );
    assert_eq!(foreign_snapshot, unknown_snapshot);

    let foreign_events = format!("/extensions/v1/sessions/{session}/runs/{foreign_run}/events");
    let unknown_events = format!("/extensions/v1/sessions/{session}/runs/missing-run/events");
    let foreign_events = request_bytes(port, "GET", &foreign_events, &headers, None);
    let unknown_events = request_bytes(port, "GET", &unknown_events, &headers, None);
    assert_eq!(
        foreign_events.0,
        403,
        "{}",
        String::from_utf8_lossy(&foreign_events.1)
    );
    assert_eq!(foreign_events, unknown_events);
    assert_no_secret(&foreign_snapshot.1, &token, INSTALLATION);
    assert_no_secret(&foreign_events.1, &token, INSTALLATION);
}

#[test]
fn manually_started_scoped_queue_preserves_extension_run_ownership() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::clone(&calls);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        if gate.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
        }
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-manual-start"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-manual-start"),
        Some(r#"{"input":"cancelled first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let first = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-manual-start"),
        Some(
            r#"{"input":"operator-started task","delivery":"queue","submission_id":"manual-start"}"#,
        ),
    );
    assert_eq!(status, 202, "{queued}");
    let cancel_path = format!("/extensions/v1/sessions/{session}/runs/{first}/cancel");
    assert_eq!(
        extension_request(
            port,
            "POST",
            &cancel_path,
            &token,
            INSTALLATION,
            Some("cancel-manual-first"),
            Some("{}"),
        )
        .0,
        200
    );
    release_tx.send(()).expect("release provider");
    let snapshot = wait_extension_finalized(port, session, &first, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "cancelled");
    let paused = wait_until(Duration::from_secs(5), || {
        let (status, inbox) =
            bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
        status == 200 && inbox["paused"].is_string()
    });
    assert!(
        paused,
        "cancelled first run must pause automatic queue draining"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let (status, started) = bearer_request(
        port,
        "POST",
        &format!("/sessions/{session}/inbox/manual-start/start"),
        Some("{}"),
    );
    assert_eq!(status, 201, "{started}");
    let manual = started["run"].as_str().expect("manual run");
    assert_ne!(manual, first);
    let snapshot = wait_extension_finalized(port, session, manual, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 2);
    assert!(control.revoke(&token));
    let (status, refused) = extension_request(
        port,
        "GET",
        &format!("/extensions/v1/sessions/{session}/snapshot?run={manual}"),
        &token,
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 401, "{refused}");
}

#[test]
fn replayed_submission_with_a_new_operation_id_does_not_charge_twice() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-replay"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let queued_body =
        r#"{"input":"same queued task","delivery":"queue","submission_id":"same-submission"}"#;
    let (status, first) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-operation-one"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{first}");
    let run = first["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    // A different extension operation id but the same submission id replays
    // the retained response. It must not consume a second run slot.
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-operation-two"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{replay}");
    assert_eq!(replay, first);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, next) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("next-operation"),
        Some(r#"{"input":"second real task"}"#),
    );
    assert_eq!(status, 201, "{next}");
    let next_run = next["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, next_run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 2);
}

#[test]
fn replayed_submission_succeeds_after_run_quota_is_exhausted() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-exhausted-replay"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let queued_body =
        r#"{"input":"only run slot","delivery":"queue","submission_id":"exhausted-submission"}"#;
    let (status, first) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-one"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{first}");
    let run = first["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-two"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{replay}");
    assert_eq!(replay, first);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, conflict) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-conflict"),
        Some(
            r#"{"input":"changed input","delivery":"queue","submission_id":"exhausted-submission"}"#,
        ),
    );
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, exhausted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-new"),
        Some(r#"{"input":"second real task"}"#),
    );
    assert_eq!(status, 429, "{exhausted}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
}

#[test]
fn revoked_scoped_observer_drains_runtime_and_unblocks_follow_up_work() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::clone(&calls);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        if gate.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
        }
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let mut limits = nxa_config::SettingsProfile::Server.default_limits();
    limits.event_control_capacity = 1;
    let (port, _, _) = spawn_with_limits(Arc::clone(&control), &base, limits);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-drain"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let scoped_runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &scoped_runs,
        &token,
        INSTALLATION,
        Some("submit-drain"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");

    let events_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    write!(
        stream,
        "GET {events_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-nxa-grant: {token}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
    )
    .expect("writes stream request");
    let mut received = Vec::new();
    let mut chunk = [0u8; 1024];
    while !String::from_utf8_lossy(&received).contains("run.started") {
        let count = stream.read(&mut chunk).expect("reads scoped stream");
        assert!(count > 0, "scoped stream closed before run.started");
        received.extend_from_slice(&chunk[..count]);
    }
    assert!(control.revoke(&token));
    release_tx.send(()).expect("release provider");
    let mut tail = Vec::new();
    stream.read_to_end(&mut tail).expect("scoped stream closes");
    let snapshot = wait_bearer_finalized(port, session, run);
    // The provider completed after revocation. Retain the operator's
    // terminal record, but discard the reply before session ingestion.
    assert_eq!(snapshot["outcome"], "refused", "{snapshot}");
    assert!(!String::from_utf8_lossy(&tail).contains("run.finished"));

    // The disconnected observer no longer consumes the runtime channel. The
    // trusted operator must still be able to start follow-up work once the
    // background drain finishes, rather than finding the session stuck busy.
    let legacy_runs = format!("/sessions/{session}/runs");
    let deadline = Instant::now() + Duration::from_secs(5);
    let next_run = loop {
        let (status, next) = bearer_request(
            port,
            "POST",
            &legacy_runs,
            Some(r#"{"input":"follow-up task","mode":"read_only"}"#),
        );
        if status == 201 {
            break next["run"].as_str().expect("run").to_owned();
        }
        assert_eq!(status, 409, "{next}");
        assert!(
            Instant::now() < deadline,
            "session stayed busy after the scoped observer disconnected: {next}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let next_snapshot = wait_bearer_finalized(port, session, &next_run);
    assert_eq!(next_snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
}

#[test]
fn gated_run_cancel_and_revocation_cut_off_later_snapshot_delivery() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        5_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-1"),
        Some(r#"{"input":"cancel me"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    let scope = OperationScope {
        principal: "planner".into(),
        installation: INSTALLATION.into(),
        generation: 1,
    };
    let (status, busy) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("busy-1"),
        Some(r#"{"input":"busy"}"#),
    );
    assert_eq!(status, 409, "{busy}");
    let busy_receipt = control.inspect_operation(&scope, "busy-1").unwrap();
    assert_eq!(
        busy_receipt.state,
        ReceiptInspection::Finished { status: 409 }
    );
    assert_eq!(
        busy_receipt.correlation.run, None,
        "a busy refusal must not borrow the active run correlation"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let cancel_path = format!("/extensions/v1/sessions/{session}/runs/{run}/cancel");
    for (index, body) in [Some("{bad"), Some(r#"{"unexpected":true}"#), None]
        .into_iter()
        .enumerate()
    {
        let operation = format!("cancel-bad-{index}");
        let (status, response) = extension_request(
            port,
            "POST",
            &cancel_path,
            &token,
            INSTALLATION,
            Some(&operation),
            body,
        );
        assert_eq!(status, 400, "{response}");
        assert!(
            control.inspect_operation(&scope, &operation).is_err(),
            "rejected cancel body must not reserve a receipt"
        );
    }
    let (status, cancelled) = extension_request(
        port,
        "POST",
        &cancel_path,
        &token,
        INSTALLATION,
        Some("cancel-1"),
        Some("{}"),
    );
    assert_eq!(status, 200, "{cancelled}");
    assert_eq!(cancelled["reply"], "accepted");
    assert_eq!(cancelled["run"], run);
    release_tx.send(()).expect("release provider");
    let snapshot = wait_extension_finalized(port, session, &run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "cancelled");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Revocation ends subsequent observation and cancellation; it does not
    // refund or fabricate a new effect.
    assert!(control.revoke(&token));
    let snapshot_path = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    for (status, _) in [
        extension_request(
            port,
            "GET",
            &snapshot_path,
            &token,
            INSTALLATION,
            None,
            None,
        ),
        extension_request(
            port,
            "POST",
            &cancel_path,
            &token,
            INSTALLATION,
            Some("cancel-2"),
            Some("{}"),
        ),
    ] {
        assert_eq!(status, 401);
    }
}

#[test]
fn revocation_while_run_is_in_flight_records_one_admitted_request() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock): (String, Mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        5_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-1"),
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
        Some("submit-1"),
        Some(r#"{"input":"hold me"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Admission happened before revocation: this accepted in-flight request is
    // recorded by its 201 response and one provider call. Revocation then cuts
    // off extension access while the normal operator surface can reconcile it.
    assert!(control.revoke(&token));
    let snapshot_ext = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    assert_eq!(
        extension_request(port, "GET", &snapshot_ext, &token, INSTALLATION, None, None,).0,
        401
    );
    release_tx.send(()).expect("release provider");
    let snapshot = wait_bearer_finalized(port, &session, &run);
    assert_eq!(snapshot["outcome"], "refused", "{snapshot}");
    assert_eq!(snapshot["run"], run);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        mock.hits.load(Ordering::SeqCst),
        1,
        "revocation caused no retry or second dispatch"
    );
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn extension_owned_development_session_has_no_task_views() {
    let (base, _mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn_development(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-tasks"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let tasks = format!("/sessions/{session}/tasks");
    assert_eq!(bearer_request(port, "GET", &tasks, None).0, 403);
    assert_eq!(
        bearer_request(
            port,
            "GET",
            &format!("{tasks}/t1/output?stream=stdout&offset=0"),
            None
        )
        .0,
        403
    );
    assert_eq!(
        bearer_request(port, "POST", &format!("{tasks}/t1/stop"), Some("{}")).0,
        403
    );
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

#[test]
fn independent_scoped_projection_and_operator_sse_overlap_for_same_run() {
    independent_projection_with_operator_sse(ProjectionCase::Ordinary);
}

#[test]
fn independent_lifecycle_projection_is_sanitized_and_opt_in() {
    independent_projection_with_operator_sse(ProjectionCase::Lifecycle);
}

#[test]
fn independent_projection_revocation_cuts_subscriber_and_preserves_operator_sse() {
    independent_projection_with_operator_sse(ProjectionCase::Revoke);
}

#[test]
fn scoped_session_listing_and_close_do_not_cross_principals() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let operations = [
        Operation::SessionCreate,
        Operation::SessionList,
        Operation::SessionInspect,
        Operation::SessionClose,
    ];
    let owner = issue_grant(&control, "owner", "project-1", 1, operations, 1, 1, 50_000);
    let other = issue_grant(&control, "other", "project-1", 1, operations, 1, 1, 50_000);
    let (port, _, _) = spawn(control, &base);
    let path = "/extensions/v1/sessions";
    let (status, created) = extension_request(
        port,
        "POST",
        path,
        &owner,
        INSTALLATION,
        Some("create"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().unwrap();
    let inspect = format!("{path}/{session}");
    let close = format!("{inspect}/close");
    let get = |path: &str, token: &str| {
        extension_request(port, "GET", path, token, INSTALLATION, None, None)
    };
    let end = |token: &str| {
        extension_request(
            port,
            "POST",
            &close,
            token,
            INSTALLATION,
            Some("close"),
            Some("{}"),
        )
    };
    assert_eq!(get(path, &owner).1, json!({"sessions":[session]}));
    assert_eq!(get(path, &other).1, json!({"sessions":[]}));
    assert_eq!(get(&inspect, &other).0, 403);
    assert_eq!(end(&other).0, 403);
    let inspected = get(&inspect, &owner).1;
    assert_eq!(inspected["read_only"], true);
    assert_eq!(
        created["execution"],
        json!({"backend":"local", "permission_mode":"strict"})
    );
    assert_eq!(inspected["execution"], created["execution"]);
    assert_eq!(end(&owner), (200, json!({"closed":true})));
    assert_eq!(
        end(&owner).0,
        403,
        "closed target no longer belongs to this grant"
    );
    let (status, _) = extension_request(
        port,
        "POST",
        path,
        &owner,
        INSTALLATION,
        Some("create"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(
        status, 403,
        "creation replay must not return a closed session"
    );
    assert_eq!(get(path, &owner).1, json!({"sessions":[]}));
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
}

#[test]
fn scoped_receipt_lookup_is_separately_authorized_and_disclosure_safe() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let reader = issue_grant(
        &control,
        "receipt-planner",
        "project-1",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::ReceiptRead,
        ],
        1,
        1,
        50_000,
    );
    let no_read = issue_grant(
        &control,
        "receipt-no-read",
        "project-1",
        1,
        [Operation::SessionCreate, Operation::RunSubmit],
        1,
        1,
        50_000,
    );
    let foreign = issue_grant(
        &control,
        "receipt-foreign",
        "project-2",
        1,
        [Operation::ReceiptRead],
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &reader,
        INSTALLATION,
        Some("create-receipt-reader"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session").to_owned();
    let (status, submitted) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session}/runs"),
        &reader,
        INSTALLATION,
        Some("submit-receipt"),
        Some(r#"{"input":"private prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run").to_owned();
    let snapshot = wait_bearer_finalized(port, &session, &run);
    assert_eq!(snapshot["outcome"], "completed");
    let hits = mock.hits.load(Ordering::SeqCst);

    let receipt_path = format!("/extensions/v1/sessions/{session}/receipts/1/submit-receipt");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &receipt_path,
        &extension_headers(&reader, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    assert_no_secret(&raw, &reader, INSTALLATION);
    let text = String::from_utf8_lossy(&raw);
    assert!(!text.contains("private prompt canary"));
    assert!(!text.contains("mock says hi"));
    assert_eq!(
        parse(&raw),
        json!({
            "state": "finished",
            "status": 201,
            "correlation": {"session": session, "run": run},
        })
    );
    assert_eq!(
        mock.hits.load(Ordering::SeqCst),
        hits,
        "receipt lookup must not dispatch"
    );

    // The same session ID and path are refused when the reader lacks the
    // separate operation, the grant owns another session, or is another subject.
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &no_read,
        INSTALLATION,
        Some("create-receipt-no-read"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let unread_session = created["session"].as_str().expect("session");
    let unread_path =
        format!("/extensions/v1/sessions/{unread_session}/receipts/1/create-receipt-no-read");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &unread_path,
        &extension_headers(&no_read, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &no_read, INSTALLATION);
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &receipt_path,
            &extension_headers(&foreign, INSTALLATION, None),
            None,
        )
        .0,
        403
    );
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &receipt_path,
            &extension_headers(&reader, OTHER_INSTALLATION, None),
            None,
        )
        .0,
        401
    );

    // Query parameters, non-canonical generations and unknown operations are
    // refused without touching the receipt or redispatching the run.
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &format!("{receipt_path}?cursor=0"),
            &extension_headers(&reader, INSTALLATION, None),
            None,
        )
        .0,
        400
    );
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &format!("/extensions/v1/sessions/{session}/receipts/01/submit-receipt"),
            &extension_headers(&reader, INSTALLATION, None),
            None,
        )
        .0,
        400
    );
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &format!("/extensions/v1/sessions/{session}/receipts/1/missing-receipt"),
            &extension_headers(&reader, INSTALLATION, None),
            None,
        )
        .0,
        409
    );
    let mut bearer_headers = extension_headers(&reader, INSTALLATION, None);
    bearer_headers.push(("authorization".to_owned(), format!("Bearer {BEARER}")));
    assert_eq!(
        request_bytes(port, "GET", &receipt_path, &bearer_headers, None).0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), hits);
}

#[cfg(unix)]
#[test]
fn lost_submit_reply_reconnect_receipt_read_does_not_redispatch() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let owner = issue_grant(
        &control,
        "lost-reply",
        "project-1",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::SessionClose,
        ],
        1,
        1,
        50_000,
    );
    let store_root = temp("lost-reply-store").join("sessions");
    let store = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("session store opens");
    let store = nxa_runtime::SessionStoreHandle::new(Box::new(store));
    let (port, _, _) =
        spawn_with_store_and_bindings(Arc::clone(&control), &base, Some(store.clone()), None);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &owner,
        INSTALLATION,
        Some("create-lost-reply"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session").to_owned();
    let runs = format!("/extensions/v1/sessions/{session}/runs");

    // Send the submit and discard the connection without reading its reply.
    let input = r#"{"input":"lost submit prompt canary"}"#;
    let headers = extension_headers(&owner, INSTALLATION, Some("submit-lost-reply"));
    let mut raw = format!("POST {runs} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n");
    for (name, value) in &headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    raw.push_str(&format!("content-length: {}\r\n\r\n{input}", input.len()));
    let mut lost_reply = TcpStream::connect(("127.0.0.1", port)).expect("lost reply connects");
    lost_reply
        .write_all(raw.as_bytes())
        .expect("lost submit written");

    let scope = OperationScope {
        principal: "lost-reply".into(),
        installation: INSTALLATION.into(),
        generation: 1,
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let inspected = loop {
        if let Ok(inspected) = control.inspect_operation(&scope, "submit-lost-reply") {
            let finished = match &inspected.state {
                ReceiptInspection::Finished { status: 201 } => true,
                ReceiptInspection::Finished { status } => {
                    panic!("lost submit finished with unexpected status {status}");
                }
                _ => false,
            };
            if finished {
                break inspected;
            }
        }
        assert!(
            Instant::now() < deadline,
            "lost submit receipt did not finish"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(lost_reply);
    let lost_run = inspected
        .correlation
        .run
        .as_deref()
        .expect("lost submit correlated its run")
        .to_owned();
    assert_eq!(
        inspected.correlation.session.as_deref(),
        Some(session.as_str())
    );
    let snapshot = wait_bearer_finalized(port, &session, &lost_run);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let close_path = format!("/extensions/v1/sessions/{session}/close");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut closed_session = false;
    for attempt in 0..16 {
        let operation_id = format!("close-lost-reply-{attempt}");
        let (status, closed) = extension_request(
            port,
            "POST",
            &close_path,
            &owner,
            INSTALLATION,
            Some(operation_id.as_str()),
            Some("{}"),
        );
        if status == 200 {
            assert_eq!(closed, json!({"closed": true}));
            closed_session = true;
            break;
        }
        assert_eq!(status, 409, "unexpected close failure: {closed}");
        assert!(
            Instant::now() < deadline,
            "session did not become closeable: {closed}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(closed_session, "session was not closed before reconnect");

    let reader = issue_grant(
        &control,
        "lost-reply",
        "project-1",
        2,
        [Operation::SessionRestore, Operation::ReceiptRead],
        1,
        1,
        50_000,
    );
    let (reconnected, _, _) =
        spawn_with_store_and_bindings(Arc::clone(&control), &base, Some(store), None);
    let restore_path = format!("/extensions/v1/sessions/{session}/restore");
    let (status, raw) = request_bytes(
        reconnected,
        "POST",
        &restore_path,
        &extension_headers(&reader, INSTALLATION, Some("reconnect-restore")),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    assert_eq!(
        parse(&raw),
        json!({
            "session": session.as_str(),
            "restored": true,
            "execution": {"backend": "local", "permission_mode": "strict"},
        }),
        "{}",
        String::from_utf8_lossy(&raw)
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let receipt_path = format!("/extensions/v1/sessions/{session}/receipts/1/submit-lost-reply");
    let (status, raw) = request_bytes(
        reconnected,
        "GET",
        &receipt_path,
        &extension_headers(&reader, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    assert_no_secret(&raw, &reader, INSTALLATION);
    let text = String::from_utf8_lossy(&raw);
    assert!(
        !text.contains(owner.as_str()),
        "old grant was echoed: {text}"
    );
    assert!(!text.contains("lost submit prompt canary"));
    assert!(!text.contains("mock says hi"));
    assert_eq!(
        parse(&raw),
        json!({
            "state": "finished",
            "status": 201,
            "correlation": {"session": session.as_str(), "run": lost_run.as_str()},
        })
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let (status, refused) = extension_request(
        reconnected,
        "POST",
        &runs,
        &owner,
        INSTALLATION,
        Some("old-generation-submit"),
        Some(r#"{"input":"must not dispatch"}"#),
    );
    assert_eq!(status, 401, "{refused}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn fork_before_refuses_stale_selection_and_branches_retained_history() {
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };

    let directory = temp("fork-before-store");
    let store_root = directory.join("sessions");
    let store = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("session store opens");
    let mut writer = store.for_project("default").expect("project store");
    let store = nxa_runtime::SessionStoreHandle::new(Box::new(store));
    let probe = store.clone();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("executor");
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server.set_session_store(store);
    let token = server.create_session().expect("live session");
    let session_id = SessionId::new(&token).expect("session id");
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                session_id.clone(),
                STORE_FORMAT_REVISION,
                7,
                Vec::new(),
                "extension",
            )
            .expect("checkpoint"),
        )
        .expect("session initializes");
    let run = RunId::new("run-fork-before").expect("run id");
    let history = [
        ModelContextItem::user_text("keep").expect("prompt"),
        ModelContextItem::assistant_text("answer", "kept").expect("answer"),
        ModelContextItem::user_text("edit").expect("prompt"),
        ModelContextItem::assistant_text("answer-later", "discarded").expect("answer"),
    ];
    assert_eq!(
        writer
            .append_source_items(&session_id, &run, &history)
            .expect("history stored"),
        4
    );
    writer.close_session(&session_id);
    drop(writer);
    let before = probe
        .load_source_records(&session_id, 0, 64)
        .expect("stored source history");
    assert_eq!(before.len(), 4);
    assert_eq!(probe.list_sessions(10).expect("listing").len(), 1);

    // The observed revision or head is stale after source advanced to 4.
    assert!(server.fork_before(&token, 3, 6, 4).is_err());
    assert!(server.fork_before(&token, 3, 7, 3).is_err());
    assert_eq!(
        probe
            .load_source_records(&session_id, 0, 64)
            .expect("source history"),
        before,
        "stale rewind must not change source history"
    );
    assert_eq!(probe.last_source_sequence(&session_id).expect("head"), 4);
    assert_eq!(probe.list_sessions(10).expect("listing").len(), 1);

    let (branch, draft) = server
        .fork_before(&token, 3, 7, 4)
        .unwrap_or_else(|error| panic!("branch refused: {}", error.message()));
    assert_ne!(branch, token);
    assert_eq!(draft.text, "edit");
    assert!(draft.images.is_empty());
    assert_eq!(
        probe
            .load_source_records(&session_id, 0, 64)
            .expect("source history"),
        before,
        "branching must not change source history"
    );
    assert_eq!(probe.last_source_sequence(&session_id).expect("head"), 4);
    let branch_id = SessionId::new(&branch).expect("branch id");
    assert!(
        probe
            .saved_identity(&branch_id)
            .expect("identity lookup")
            .is_some_and(|(project, _, _)| project == "default"),
        "branch is persisted in the source project"
    );
    let retained = probe
        .load_source_records(&branch_id, 0, 64)
        .expect("branch history");
    assert_eq!(retained.len(), 2);
    assert_eq!(retained[0].session(), &branch_id);
    assert_eq!(retained[0].sequence(), 1);
    assert_eq!(retained[0].item(), before[0].item());
    assert_eq!(retained[1].session(), &branch_id);
    assert_eq!(retained[1].sequence(), 2);
    assert_eq!(retained[1].item(), before[1].item());
    assert_eq!(probe.list_sessions(10).expect("listing").len(), 2);

    drop(probe);
    drop(server);
    drop(executor);
    let _ = std::fs::remove_dir_all(directory);
}
