#![forbid(unsafe_code)]

//! Cross-transport parity: loopback HTTP (`nxa-server`) against a real
//! `nxa-headless --stdio` child.
//!
//! Both transports use the same scripted provider and fake tools; results are
//! normalized rather than compared byte-for-byte: ids, timestamps, transport
//! framing and text-delta batching boundaries are not part of the comparison.
//! The `explore` submodule adds a real loopback provider with explicit Helper
//! collection and asserts the permitted host tool-schema differences.

#[path = "parity/explore.rs"]
mod explore;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nxa_core::{
    ApproveCommand, CancelCommand, CommandReply, DenyCommand, EventPayload, GetSnapshotCommand,
    RequestId, RunEvent, RunId, SessionId, SubmitCommand,
};
use nxa_wire::{Op, SpawnOptions, StdioClient};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const WAIT: Duration = Duration::from_secs(10);
const STREAM_TIMEOUT: Duration = Duration::from_secs(15);
const REPLY: &str = "accepted";

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_nxa-headless"))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nxa-parity-{label}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).expect("temp directory");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("current-thread runtime")
}

// ---------------------------------------------------------------------------
// Loopback HTTP transport
// ---------------------------------------------------------------------------

fn address(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// Starts the demo server on an ephemeral loopback port.
fn spawn_server() -> u16 {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("test executor builds");
    let server = nxa_server::Server::scripted_for_tests(runtime.handle().clone());
    serve(server, runtime)
}

/// Serves one configured server on an ephemeral loopback port.
fn serve(server: nxa_server::Server, runtime: tokio::runtime::Runtime) -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("ephemeral port binds");
    let port = listener.local_addr().expect("port known").port();
    let server = Arc::new(server);
    std::thread::spawn(move || {
        // The executor outlives the test: it is reclaimed at process exit.
        std::mem::forget(runtime);
        for stream in listener.incoming().flatten() {
            let server = Arc::clone(&server);
            std::thread::spawn(move || server.handle_connection(stream));
        }
    });
    port
}

fn http_request(
    port: u16,
    token: Option<&str>,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(Value::to_string);
    let mut raw = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n");
    if let Some(token) = token {
        raw.push_str(&format!("authorization: Bearer {token}\r\n"));
    }
    raw.push_str("connection: close\r\n");
    if let Some(payload) = &payload {
        raw.push_str(&format!(
            "content-type: application/json\r\ncontent-length: {}\r\n",
            payload.len()
        ));
    }
    raw.push_str("\r\n");
    if let Some(payload) = payload {
        raw.push_str(&payload);
    }
    let mut stream = TcpStream::connect(address(port)).expect("loopback connects");
    stream.set_read_timeout(Some(WAIT)).expect("timeout sets");
    stream.write_all(raw.as_bytes()).expect("request writes");
    let mut body = Vec::new();
    stream.read_to_end(&mut body).expect("response reads");
    let text = String::from_utf8_lossy(&body);
    let (head, payload) = text.split_once("\r\n\r\n").expect("framed response");
    let status = head
        .split_whitespace()
        .nth(1)
        .expect("status line")
        .parse()
        .expect("numeric status");
    (
        status,
        serde_json::from_str(payload).expect("JSON response body"),
    )
}

fn get_json(port: u16, path: &str) -> (u16, Value) {
    http_request(port, None, "GET", path, None)
}

fn post_json(port: u16, path: &str, body: &Value) -> (u16, Value) {
    http_request(port, None, "POST", path, Some(body))
}

fn http_create(port: u16) -> String {
    let (status, reply) = post_json(port, "/sessions", &json!({}));
    assert_eq!(status, 201, "session is created: {reply}");
    reply["session"].as_str().expect("session token").to_owned()
}

fn http_submit(port: u16, session: &str, input: &str) -> (String, String) {
    let (status, reply) = post_json(
        port,
        &format!("/sessions/{session}/runs"),
        &json!({ "input": input, "profile": "parity-test" }),
    );
    assert_eq!(status, 201, "work is accepted: {reply}");
    (
        reply["reply"].as_str().expect("submit reply").to_owned(),
        reply["run"].as_str().expect("run id").to_owned(),
    )
}

struct EventStream {
    socket: TcpStream,
    buffer: Vec<u8>,
}

impl EventStream {
    fn attach(port: u16, session: &str, run: &str) -> Self {
        Self::attach_with_auth(port, session, run, None)
    }

    fn attach_with_auth(port: u16, session: &str, run: &str, token: Option<&str>) -> Self {
        let mut socket = TcpStream::connect(address(port)).expect("loopback connects");
        socket
            .set_read_timeout(Some(STREAM_TIMEOUT))
            .expect("timeout sets");
        let auth = token
            .map(|token| format!("authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        socket
            .write_all(
                format!(
                    "GET /sessions/{session}/runs/{run}/events HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n{auth}\r\n"
                )
                .as_bytes(),
            )
            .expect("SSE subscribes");
        Self {
            socket,
            buffer: Vec::new(),
        }
    }

    fn next(&mut self) -> Value {
        loop {
            if let Some(event) = self.take_event() {
                return event;
            }
            let mut chunk = [0u8; 4096];
            match self.socket.read(&mut chunk) {
                Ok(0) => panic!("stream closed before the terminal event"),
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                Err(error) => panic!("stream read failed: {error}"),
            }
        }
    }

    fn take_event(&mut self) -> Option<Value> {
        while let Some(end) = self
            .buffer
            .windows(2)
            .position(|window| window == b"\n\n")
            .map(|index| index + 2)
        {
            let frame = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
            self.buffer.drain(..end);
            for line in frame.lines() {
                if let Some(payload) = line.strip_prefix("data: ") {
                    return Some(serde_json::from_str(payload).expect("event JSON"));
                }
            }
        }
        None
    }
}

fn http_decide(port: u16, session: &str, run: &str, decision: Decision, notice: &Value) -> String {
    let approval = notice["detail"]["approval"]
        .as_str()
        .expect("approval identity");
    let call = notice["detail"]["call"].as_str().expect("call identity");
    let (status, reply) = post_json(
        port,
        &format!("/sessions/{session}/runs/{run}/{}", decision.route()),
        &json!({ "approval": approval, "call": call }),
    );
    assert_eq!(status, 200, "decision is accepted: {reply}");
    reply["reply"].as_str().expect("decision reply").to_owned()
}

fn http_cancel(port: u16, session: &str, run: &str) -> String {
    let (status, reply) = post_json(
        port,
        &format!("/sessions/{session}/runs/{run}/cancel"),
        &json!({}),
    );
    assert_eq!(status, 200, "cancel is accepted: {reply}");
    reply["reply"].as_str().expect("cancel reply").to_owned()
}

fn http_snapshot(port: u16, session: &str, run: &str) -> SnapshotView {
    let (status, snapshot) = get_json(port, &format!("/sessions/{session}/snapshot?run={run}"));
    assert_eq!(status, 200, "snapshot is available: {snapshot}");
    SnapshotView::from_json(&snapshot)
}

// ---------------------------------------------------------------------------
// stdio transport
// ---------------------------------------------------------------------------

fn child_options(home: &TempDir) -> SpawnOptions {
    SpawnOptions {
        env: vec![
            ("HOME".into(), home.path.as_os_str().to_owned()),
            ("XDG_CONFIG_HOME".into(), home.path.join("config").into()),
            ("XDG_DATA_HOME".into(), home.path.join("data").into()),
        ],
        env_remove: vec!["NXA_CONFIG".into(), "XDG_STATE_HOME".into()],
        stderr: Some(Box::new(|_line| {})),
    }
}

fn child_create(client: &StdioClient) -> SessionId {
    child_create_session(client, None, false).0
}

fn child_create_session(
    client: &StdioClient,
    model: Option<&str>,
    helpers: bool,
) -> (SessionId, Value) {
    let reply = runtime()
        .block_on(client.request(
            Op::SessionCreate {
                model: model.map(str::to_owned),
                project_root: None,
                helpers,
            },
            WAIT,
        ))
        .expect("session.create replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    let result = reply.result.expect("result");
    (
        SessionId::new(result["session"].as_str().expect("session id")).expect("valid session id"),
        result,
    )
}

fn child_submit(client: &StdioClient, session: &SessionId, input: &str) -> (String, RunId) {
    let reply = runtime()
        .block_on(client.request(
            Op::Submit {
                command: SubmitCommand {
                    request: RequestId::new("req-parity-submit").unwrap(),
                    session: session.clone(),
                    input: input.to_owned(),
                    images: Vec::new(),
                    profile: "parity-test".to_owned(),
                    read_only: false,
                },
                skill: None,
                model: None,
            },
            WAIT,
        ))
        .expect("submit replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    (
        nxa_wire::reply_name(reply.reply).to_owned(),
        RunId::new(
            reply.result.as_ref().expect("result")["run"]
                .as_str()
                .expect("run id"),
        )
        .expect("valid run id"),
    )
}

fn next_child_event(receiver: &mut mpsc::Receiver<RunEvent>) -> RunEvent {
    match runtime().block_on(async { tokio::time::timeout(WAIT, receiver.recv()).await }) {
        Ok(Some(event)) => event,
        Ok(None) => panic!("session event stream closed early"),
        Err(_) => panic!("session event stream timed out"),
    }
}

fn child_decide(
    client: &StdioClient,
    decision: Decision,
    run: &RunId,
    notice: &nxa_core::ApprovalNotice,
) -> String {
    let runtime = runtime();
    let reply = match decision {
        Decision::Approve => runtime.block_on(client.request(
            Op::Approve(ApproveCommand {
                request: RequestId::new("req-parity-approve").unwrap(),
                approval: notice.approval.clone(),
                run: run.clone(),
                call: notice.call.clone(),
            }),
            WAIT,
        )),
        Decision::Deny => runtime.block_on(client.request(
            Op::Deny(DenyCommand {
                request: RequestId::new("req-parity-deny").unwrap(),
                approval: notice.approval.clone(),
                run: run.clone(),
                call: notice.call.clone(),
            }),
            WAIT,
        )),
        Decision::Cancel => runtime.block_on(client.request(
            Op::Cancel(CancelCommand {
                request: RequestId::new("req-parity-cancel").unwrap(),
                run: run.clone(),
            }),
            WAIT,
        )),
    }
    .expect("decision replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    nxa_wire::reply_name(reply.reply).to_owned()
}

fn child_snapshot(client: &StdioClient, run: &RunId) -> SnapshotView {
    SnapshotView::from_json(&child_snapshot_json(client, run))
}

fn child_snapshot_json(client: &StdioClient, run: &RunId) -> Value {
    let reply = runtime()
        .block_on(client.request(
            Op::Snapshot(GetSnapshotCommand {
                request: RequestId::new("req-parity-snapshot").unwrap(),
                run: run.clone(),
            }),
            WAIT,
        ))
        .expect("snapshot replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    reply.result.expect("snapshot result")
}

// ---------------------------------------------------------------------------
// Normalization
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Approve,
    Deny,
    Cancel,
}

impl Decision {
    fn route(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Deny => "deny",
            Self::Cancel => "cancel",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Deny => "deny",
            Self::Cancel => "cancel",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct EventView {
    seq: u64,
    payload_type: String,
    text: Option<String>,
    status: Option<String>,
    effect: Option<String>,
    outcome: Option<String>,
}

impl EventView {
    fn from_http(value: &Value) -> Self {
        let payload_type = value["kind"].as_str().expect("HTTP event kind").to_owned();
        let detail = &value["detail"];
        Self {
            seq: value["seq"].as_u64().expect("HTTP event sequence"),
            payload_type: payload_type.clone(),
            text: detail
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_owned),
            status: (payload_type == "tool-finished")
                .then(|| detail["outcome"]["status"].as_str().map(str::to_owned))
                .flatten(),
            effect: (payload_type == "tool-finished")
                .then(|| detail["outcome"]["effect"].as_str().map(str::to_owned))
                .flatten(),
            outcome: (payload_type == "run-finished")
                .then(|| detail["outcome"].as_str().map(str::to_owned))
                .flatten(),
        }
    }

    fn from_wire(event: &RunEvent) -> Self {
        let value = nxa_wire::encode_run_event(event);
        let payload = &value["payload"];
        let payload_type = payload["type"]
            .as_str()
            .expect("wire event type")
            .to_owned();
        Self {
            seq: value["seq"].as_u64().expect("wire event sequence"),
            payload_type: payload_type.clone(),
            text: payload
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_owned),
            status: (payload_type == "tool-finished")
                .then(|| payload["outcome"]["status"].as_str().map(str::to_owned))
                .flatten(),
            effect: (payload_type == "tool-finished")
                .then(|| payload["outcome"]["effect"].as_str().map(str::to_owned))
                .flatten(),
            outcome: (payload_type == "run-finished")
                .then(|| payload["outcome"].as_str().map(str::to_owned))
                .flatten(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct SnapshotView {
    lifecycle: String,
    outcome: Option<String>,
    tools: Vec<(String, String)>,
}

impl SnapshotView {
    fn from_json(value: &Value) -> Self {
        let tools = value["known_outcomes"]
            .as_array()
            .expect("known outcomes")
            .iter()
            .map(|summary| {
                (
                    summary["status"].as_str().expect("status").to_owned(),
                    summary["effect"].as_str().expect("effect").to_owned(),
                )
            })
            .collect();
        Self {
            lifecycle: value["lifecycle"].as_str().expect("lifecycle").to_owned(),
            outcome: value["outcome"].as_str().map(str::to_owned),
            tools,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedRun {
    submit_reply: String,
    decision: Option<(String, String)>,
    event_types: Vec<String>,
    text: String,
    tools: Vec<(String, String)>,
    terminal: String,
    snapshot: SnapshotView,
}

fn normalize(
    events: &[EventView],
    submit_reply: String,
    decision: Option<(String, String)>,
    snapshot: SnapshotView,
) -> NormalizedRun {
    let mut event_types = Vec::new();
    let mut text = String::new();
    let mut tools = Vec::new();
    let mut terminal = String::new();
    for event in events {
        // Text batching boundaries differ between transports; one logical
        // assistant-text entry is enough for the type sequence, and the full
        // concatenation is compared separately.
        let repeated_text = event.payload_type == "assistant-text"
            && event_types.last().map(String::as_str) == Some("assistant-text");
        if !repeated_text {
            event_types.push(event.payload_type.clone());
        }
        if let Some(part) = &event.text {
            text.push_str(part);
        }
        if event.payload_type == "tool-finished" {
            tools.push((
                event.status.clone().expect("tool status"),
                event.effect.clone().expect("tool effect"),
            ));
        }
        if let Some(outcome) = &event.outcome {
            terminal.clone_from(outcome);
        }
    }
    NormalizedRun {
        submit_reply,
        decision,
        event_types,
        text,
        tools,
        terminal,
        snapshot,
    }
}

// ---------------------------------------------------------------------------
// Scenario drivers
// ---------------------------------------------------------------------------

fn http_run(input: &str, decision: Decision) -> NormalizedRun {
    let port = spawn_server();
    let session = http_create(port);
    let (submit_reply, run) = http_submit(port, &session, input);
    let mut stream = EventStream::attach(port, &session, &run);
    let mut views = Vec::new();
    let mut decision_reply = None;
    loop {
        let event = stream.next();
        let view = EventView::from_http(&event);
        if view.payload_type == "approval-required" {
            let reply = if decision == Decision::Cancel {
                http_cancel(port, &session, &run)
            } else {
                http_decide(port, &session, &run, decision, &event)
            };
            decision_reply = Some((decision.name().to_owned(), reply));
        }
        let terminal = view.payload_type == "run-finished";
        views.push(view);
        if terminal {
            break;
        }
    }
    let snapshot = http_snapshot(port, &session, &run);
    normalize(&views, submit_reply, decision_reply, snapshot)
}

fn child_run(input: &str, decision: Decision) -> NormalizedRun {
    let home = TempDir::new("child");
    let (client, ready) = StdioClient::spawn_with_options(
        &bin(),
        &[
            std::ffi::OsString::from("--stdio"),
            std::ffi::OsString::from("--scripted-provider"),
        ],
        child_options(&home),
    )
    .expect("stdio child starts");
    assert_eq!(ready.protocol, 1);
    let session = child_create(&client);
    let mut receiver = client.register_session(session.clone());
    let (submit_reply, run) = child_submit(&client, &session, input);
    let mut views = Vec::new();
    let mut decision_reply = None;
    let mut last_seq = None;
    loop {
        let event = next_child_event(&mut receiver);
        let view = EventView::from_wire(&event);
        if let Some(previous) = last_seq {
            assert!(
                view.seq > previous,
                "child raw arrival order is not increasing: seq {} after {previous}",
                view.seq
            );
        }
        last_seq = Some(view.seq);
        if view.payload_type == "approval-required"
            && let EventPayload::ApprovalRequired(notice) = event.payload()
        {
            let reply = child_decide(&client, decision, &run, notice);
            decision_reply = Some((decision.name().to_owned(), reply));
        }
        let terminal = view.payload_type == "run-finished";
        views.push(view);
        if terminal {
            break;
        }
    }
    assert_eq!(
        views.last().expect("terminal event").payload_type,
        "run-finished",
        "the terminal event must be last in its run"
    );
    // A terminal must not be followed by another event of the same run. Wait
    // briefly so a late data frame would be observed rather than missed.
    loop {
        match runtime().block_on(async {
            tokio::time::timeout(Duration::from_millis(250), receiver.recv()).await
        }) {
            Ok(Some(event)) if event.run() == &run => {
                panic!(
                    "child wrote event seq {} after the terminal event",
                    event.seq()
                );
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    let snapshot = child_snapshot(&client, &run);
    client.shutdown(Duration::from_secs(5));
    normalize(&views, submit_reply, decision_reply, snapshot)
}

fn assert_parity(input: &str, decision: Decision) -> NormalizedRun {
    let http = http_run(input, decision);
    let child = child_run(input, decision);
    assert_eq!(child, http, "HTTP and stdio results differ");
    child
}

#[test]
fn plain_completed_run_matches_across_transports() {
    let result = assert_parity("hello", Decision::Approve);
    assert_eq!(result.submit_reply, REPLY);
    assert_eq!(result.terminal, "completed");
    assert_eq!(result.snapshot.lifecycle, "finalized");
}

#[test]
fn denied_mutation_matches_across_transports() {
    let result = assert_parity("hello", Decision::Deny);
    assert_eq!(result.submit_reply, REPLY);
    assert_eq!(result.decision, Some(("deny".to_owned(), REPLY.to_owned())));
    assert!(
        result.tools.iter().any(|(status, _)| status == "Denied"),
        "the denied mutation is recorded: {:?}",
        result.tools
    );
    assert_eq!(result.terminal, "completed");
    assert_eq!(result.snapshot.lifecycle, "finalized");
}

#[test]
fn approved_mutation_matches_across_transports() {
    let result = assert_parity("hello", Decision::Approve);
    assert_eq!(
        result.decision,
        Some(("approve".to_owned(), REPLY.to_owned()))
    );
    assert!(
        result
            .tools
            .iter()
            .any(|(status, effect)| status == "Succeeded" && effect == "KnownApplied"),
        "the approved mutation is recorded: {:?}",
        result.tools
    );
    assert_eq!(result.terminal, "completed");
    assert_eq!(result.snapshot.lifecycle, "finalized");
}

#[test]
fn cancelled_active_run_matches_across_transports() {
    let result = assert_parity("hello", Decision::Cancel);
    assert_eq!(
        result.decision,
        Some(("cancel".to_owned(), REPLY.to_owned()))
    );
    assert_eq!(result.terminal, "cancelled");
    assert_eq!(result.snapshot.lifecycle, "finalized");
    assert_eq!(result.snapshot.outcome.as_deref(), Some("cancelled"));
}
