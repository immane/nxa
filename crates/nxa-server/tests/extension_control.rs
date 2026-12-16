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
use std::time::Duration;

use nxa_server::Server;
use nxa_server::control::{ExtensionControl, GrantSpec, Operation};
use nxa_server::projects::ProjectCatalog;
use serde_json::{Value, json};

use crate::support::serve_mock;

const INSTALLATION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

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

fn request(
    port: u16,
    method: &str,
    path: &str,
    grant: Option<(&str, &str)>,
    operation: Option<&str>,
    body: Option<&str>,
) -> (u16, Value) {
    let mut extra = String::new();
    if let Some((token, installation)) = grant {
        extra.push_str(&format!(
            "x-nxa-grant: {token}\r\nx-nxa-installation: {installation}\r\n"
        ));
    }
    if let Some(operation) = operation {
        extra.push_str(&format!("x-nxa-operation: {operation}\r\n"));
    }
    let body = body.unwrap_or("");
    let raw = format!(
        "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n{extra}content-length: {}\r\n\r\n{body}",
        body.len()
    );
    let (status, bytes) = round_trip(port, &raw);
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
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

fn grant(
    control: &ExtensionControl,
    principal: &str,
    project: &str,
    generation: u64,
    operations: impl IntoIterator<Item = Operation>,
) -> String {
    control
        .issue(
            GrantSpec {
                principal: principal.into(),
                installation: INSTALLATION.into(),
                generation,
                project: project.into(),
                models: vec!["m".into()],
                operations: operations.into_iter().collect::<BTreeSet<_>>(),
                max_sessions: 1,
                max_runs: 2,
                expires_ms: 1_100,
            },
            1_000,
        )
        .expect("grant issues")
}

fn spawn(control: Arc<ExtensionControl>, endpoint: &str, project: &str) -> (u16, PathBuf, PathBuf) {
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
    let mut server = Server::new(runtime.handle().clone());
    server.set_config(configured(endpoint), None);
    server
        .set_tools_mode(nxa_server::ToolsMode::RealFiles { root: root.clone() })
        .expect("tools");
    server.set_projects(catalog, None);
    server.set_auth_token(&"b".repeat(64)).expect("bearer");
    server.set_extension_control(control);
    let server = Arc::new(server);
    std::thread::spawn(move || {
        std::mem::forget(runtime);
        for stream in listener.incoming().flatten() {
            let server = Arc::clone(&server);
            std::thread::spawn(move || server.handle_connection(stream));
        }
    });
    let _ = project;
    (port, a, b)
}

#[test]
fn granted_adapter_scopes_two_projects_models_and_receipts() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000);
    let first = grant(
        &control,
        "planner",
        "project-1",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunCancel,
            Operation::RunSnapshot,
        ],
    );
    let second = grant(
        &control,
        "planner-two",
        "project-2",
        1,
        [Operation::SessionCreate, Operation::RunSnapshot],
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base, "project-1");
    let host = Some((first.as_str(), INSTALLATION));

    let (status, capabilities) =
        request(port, "GET", "/extensions/v1/capabilities", host, None, None);
    assert_eq!(status, 200, "{capabilities}");
    assert_eq!(capabilities["protocol"]["min"], 1);
    assert!(
        capabilities["features"]
            .as_array()
            .unwrap()
            .contains(&json!("run.submit"))
    );
    assert_eq!(capabilities["read_only"], true);
    assert_eq!(capabilities["epoch"], 1);

    // The grant does not replace normal operator authentication or allow
    // admin, decision, plugin, or configuration routes.
    let approve = "/extensions/v1/sessions/s/runs/r/approve";
    let (status, _) = request(port, "POST", approve, host, Some("op-approve"), Some("{}"));
    assert_eq!(status, 404);
    let (status, _) = request(
        port,
        "POST",
        "/config/providers",
        host,
        Some("op-admin"),
        Some("{}"),
    );
    assert_eq!(status, 401);
    let (status, _) = request(port, "POST", "/sessions", None, None, Some("{}"));
    assert_eq!(status, 401, "legacy bearer boundary is unchanged");

    // Installation and model ceilings are enforced before a session is built.
    let wrong = "c".repeat(64);
    let (status, _) = request(
        port,
        "GET",
        "/extensions/v1/capabilities",
        Some((first.as_str(), &wrong)),
        None,
        None,
    );
    assert_eq!(status, 401);
    let (status, _) = request(
        port,
        "POST",
        "/extensions/v1/sessions",
        host,
        Some("create-denied-model"),
        Some(r#"{"provider":"mock","model":"other"}"#),
    );
    assert_eq!(status, 403);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);

    let (status, created) = request(
        port,
        "POST",
        "/extensions/v1/sessions",
        host,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let (status, replay) = request(
        port,
        "POST",
        "/extensions/v1/sessions",
        host,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(replay, created);
    let (status, _) = request(
        port,
        "POST",
        "/extensions/v1/sessions",
        host,
        Some("create-1"),
        Some(r#"{"provider":"other-provider","model":"m"}"#),
    );
    assert_eq!(status, 409);

    let runs = format!("/extensions/v1/sessions/{session}/runs");
    // Only the sanitized input/profile form reaches admission. Queue,
    // writable mode, model switches, approval/helper elevation are rejected.
    for body in [
        r#"{"input":"hi","mode":"auto"}"#,
        r#"{"input":"hi","delivery":"queue","submission_id":"q1"}"#,
        r#"{"input":"hi","model":"other"}"#,
        r#"{"input":"hi","allow_helper_edits":true}"#,
    ] {
        let (status, _) = request(port, "POST", &runs, host, Some("bad-elevation"), Some(body));
        assert_eq!(status, 400);
    }
    let (status, submitted) = request(
        port,
        "POST",
        &runs,
        host,
        Some("submit-1"),
        Some(r#"{"input":"hello"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let (status, replay) = request(
        port,
        "POST",
        &runs,
        host,
        Some("submit-1"),
        Some(r#"{"input":"hello"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(replay, submitted);
    for _ in 0..200 {
        if mock.hits.load(Ordering::SeqCst) == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        mock.hits.load(Ordering::SeqCst),
        1,
        "receipt replay makes no second call"
    );
    let (status, _) = request(
        port,
        "POST",
        &runs,
        host,
        Some("submit-1"),
        Some(r#"{"input":"changed"}"#),
    );
    assert_eq!(status, 409);

    let snapshot = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    let (status, snap) = request(port, "GET", &snapshot, host, None, None);
    assert_eq!(status, 200, "{snap}");
    assert_eq!(snap["lifecycle"], "finalized", "{snap}");
    assert!(snap["content_truncated"] == false, "{snap}");
    let other = Some((second.as_str(), INSTALLATION));
    let (status, _) = request(port, "GET", &snapshot, other, None, None);
    assert_eq!(status, 403, "foreign grant cannot inspect snapshot");
    let (status, _) = request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session}/runs/{run}/cancel"),
        other,
        Some("foreign-cancel"),
        Some("{}"),
    );
    assert_eq!(status, 403, "foreign grant cannot cancel run");
    assert_eq!(
        snapshot,
        format!("/extensions/v1/sessions/{session}/snapshot?run={run}")
    );

    // Exact expiry, revocation, and changed installation cut off subsequent
    // access and prevent receipt retrieval.
    control.set_now(1_100);
    let (status, _) = request(port, "GET", "/extensions/v1/capabilities", host, None, None);
    assert_eq!(status, 403);
    control.revoke(&first);
    control.set_now(1_000);
    let (status, _) = request(
        port,
        "POST",
        &runs,
        host,
        Some("submit-1"),
        Some(r#"{"input":"hello"}"#),
    );
    assert_eq!(status, 401);
    let (_, bytes) = round_trip(
        port,
        &format!(
            "GET /extensions/v1/capabilities HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-nxa-grant: {first}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
        ),
    );
    let response = String::from_utf8_lossy(&bytes);
    assert!(!response.contains(&"b".repeat(64)));
}
