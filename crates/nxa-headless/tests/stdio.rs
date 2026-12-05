#![forbid(unsafe_code)]

//! End-to-end coverage for `nxa-headless --stdio`.
//!
//! Every child runs with an isolated `HOME`/`XDG_CONFIG_HOME` so no user
//! configuration is read. Every wait is bounded; a stuck child is killed and
//! the test fails with the captured stderr.

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

const WAIT: Duration = Duration::from_secs(10);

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
            "nxa-stdio-{label}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).expect("temp directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .expect("private temp directory");
        }
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

enum StreamEvent {
    Frame(String),
    Eof,
}

struct StdioChild {
    child: Child,
    stdin: Option<ChildStdin>,
    stderr: Option<ChildStderr>,
    frames: Option<Receiver<StreamEvent>>,
    reader: Option<thread::JoinHandle<()>>,
    paused: Option<Arc<AtomicBool>>,
    stop: Arc<AtomicBool>,
    deferred: VecDeque<Map<String, Value>>,
    _home: TempDir,
}

impl StdioChild {
    fn spawn(label: &str, args: &[&str], envs: &[(&str, &str)]) -> Self {
        let home = TempDir::new(label);
        let mut command = Command::new(bin());
        command
            .args(["--stdio"])
            .args(args)
            .env("HOME", &home.path)
            .env("XDG_CONFIG_HOME", home.path.join("config"))
            .env("XDG_DATA_HOME", home.path.join("data"))
            .env_remove("NXA_CONFIG")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in envs {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("stdio child starts");
        let stdin = child.stdin.take();
        let stderr = child.stderr.take();
        let stdout = child.stdout.take().expect("stdout pipe");
        let paused = Arc::new(AtomicBool::new(false));
        let pause = Arc::clone(&paused);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let (sender, frames) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                if pause.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        let _ = sender.send(StreamEvent::Eof);
                        return;
                    }
                    Ok(_) => {
                        if sender.send(StreamEvent::Frame(line)).is_err() {
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = sender.send(StreamEvent::Eof);
                        return;
                    }
                }
            }
        });
        Self {
            child,
            stdin,
            stderr,
            frames: Some(frames),
            reader: Some(reader),
            paused: Some(paused),
            stop,
            deferred: VecDeque::new(),
            _home: home,
        }
    }

    fn send_value(&mut self, value: &Value) {
        let mut line = serde_json::to_vec(value).expect("frame encodes");
        line.push(b'\n');
        self.send_raw(&line);
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        let _ = stdin.write_all(bytes);
        let _ = stdin.flush();
    }

    fn close_stdin(&mut self) {
        self.stdin.take();
    }

    fn pause_reading(&mut self) {
        if let Some(paused) = &self.paused {
            paused.store(true, Ordering::SeqCst);
        }
    }

    fn next_frame(&mut self, timeout: Duration) -> Map<String, Value> {
        match self.next_frame_or_eof(timeout) {
            Some(frame) => frame,
            None => {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("stdout ended before the expected frame\n{}", self.stderr());
            }
        }
    }

    fn next_frame_or_eof(&mut self, timeout: Duration) -> Option<Map<String, Value>> {
        if let Some(frame) = self.deferred.pop_front() {
            return Some(frame);
        }
        let frames = self.frames.as_ref().expect("frame reader is installed");
        match frames.recv_timeout(timeout) {
            Ok(StreamEvent::Frame(line)) => {
                let value: Value =
                    serde_json::from_str(line.trim()).expect("child writes valid JSON frames");
                Some(value.as_object().expect("frame is an object").clone())
            }
            Ok(StreamEvent::Eof) | Err(_) => None,
        }
    }

    fn wait_for_frame<F>(&mut self, timeout: Duration, mut predicate: F) -> Map<String, Value>
    where
        F: FnMut(&Map<String, Value>) -> bool,
    {
        let deadline = Instant::now() + timeout;
        let mut skipped = VecDeque::new();
        loop {
            let Some(frame) =
                self.next_frame_or_eof(deadline.saturating_duration_since(Instant::now()))
            else {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("stdout ended before the expected frame\n{}", self.stderr());
            };
            if predicate(&frame) {
                while let Some(frame) = skipped.pop_back() {
                    self.deferred.push_front(frame);
                }
                return frame;
            }
            skipped.push_back(frame);
        }
    }

    fn wait_for_kind(&mut self, kind: &str, timeout: Duration) -> Map<String, Value> {
        self.wait_for_frame(timeout, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some(kind)
        })
    }

    fn wait_for_reply(&mut self, id: &str, timeout: Duration) -> Map<String, Value> {
        self.wait_for_frame(timeout, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("reply")
                && frame.get("id").and_then(Value::as_str) == Some(id)
        })
    }

    fn wait_for_event(&mut self, payload: &str, timeout: Duration) -> Map<String, Value> {
        self.wait_for_frame(timeout, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
                && frame
                    .get("payload")
                    .and_then(|payload| payload.get("type"))
                    .and_then(Value::as_str)
                    == Some(payload)
        })
    }

    fn handshake(&mut self) {
        self.send_value(&hello(1, 1));
        let ready = self.wait_for_kind("ready", WAIT);
        assert_eq!(ready["protocol"], 1);
    }

    fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("child status") {
                self.stop.store(true, Ordering::SeqCst);
                if let Some(reader) = self.reader.take() {
                    let _ = reader.join();
                }
                return status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("child did not exit within {timeout:?}\n{}", self.stderr());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stderr(&mut self) -> String {
        let Some(stderr) = self.stderr.as_mut() else {
            return String::new();
        };
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    }
}

impl Drop for StdioChild {
    fn drop(&mut self) {
        if let Some(paused) = &self.paused {
            paused.store(false, Ordering::SeqCst);
        }
        self.stop.store(true, Ordering::SeqCst);
        if let Some(stdin) = self.stdin.take() {
            drop(stdin);
        }
        if self.reader.is_some() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn hello(min: u32, max: u32) -> Value {
    json!({
        "v": 1,
        "kind": "hello",
        "protocol": { "min": min, "max": max },
        "client": "nxa-test/0",
    })
}

fn request(id: &str, op: &str, fields: Value) -> Value {
    let mut object = json!({ "v": 1, "kind": "request", "id": id, "op": op });
    if let Value::Object(fields) = fields {
        for (key, value) in fields {
            object[key] = value;
        }
    }
    object
}

fn session_of(reply: &Map<String, Value>) -> String {
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    reply["result"]["session"]
        .as_str()
        .expect("session.create result has session")
        .to_owned()
}

fn create_session(child: &mut StdioChild, id: &str) -> String {
    child.send_value(&request(id, "session.create", json!({})));
    let reply = child.wait_for_reply(id, WAIT);
    session_of(&reply)
}

fn approve_notice(child: &mut StdioChild, id: &str, notice: &Map<String, Value>) -> String {
    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();
    child.send_value(&request(
        id,
        "approve",
        json!({
            "request": format!("req-{id}"),
            "run": notice["run"],
            "call": call,
            "approval": approval,
        }),
    ));
    child.wait_for_reply(id, WAIT)["reply"]
        .as_str()
        .expect("reply")
        .to_owned()
}

fn submit(child: &mut StdioChild, id: &str, session: &str, input: &str) -> String {
    child.send_value(&request(
        id,
        "submit",
        json!({
            "session": session,
            "request": format!("req-{id}"),
            "input": input,
            "profile": "stdio-test",
        }),
    ));
    let reply = child.wait_for_reply(id, WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    reply["result"]["run"]
        .as_str()
        .expect("submit result has run")
        .to_owned()
}

#[test]
fn handshake_reports_ready_fields_and_history_capability() {
    let mut child = StdioChild::spawn("ready", &["--scripted-provider"], &[]);
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["protocol"], 1);
    assert_eq!(ready["v"], 1);
    assert!(
        ready["server"]
            .as_str()
            .expect("server identity")
            .starts_with("nxa-headless/")
    );
    let capabilities: HashSet<&str> = ready["capabilities"]
        .as_array()
        .expect("capabilities")
        .iter()
        .map(|value| value.as_str().expect("capability name"))
        .collect();
    for expected in [
        "sessions",
        "submit",
        "skills",
        "cancel",
        "approvals",
        "snapshot",
    ] {
        assert!(capabilities.contains(expected), "{capabilities:?}");
    }
    assert!(
        !capabilities.contains("history"),
        "history is only advertised with --history"
    );
    assert_eq!(ready["limits"]["max_frame_bytes"], 1_048_576_u64);
    assert_eq!(ready["limits"]["max_pending_requests"], 64);
    assert_eq!(ready["limits"]["max_sessions"], 8);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn unsupported_protocol_version_exits_three() {
    let mut child = StdioChild::spawn("version", &["--scripted-provider"], &[]);
    child.send_value(&hello(2, 2));
    let error = child.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "unsupported-version");
    assert_eq!(error["supported"]["min"], 1);
    assert_eq!(error["supported"]["max"], 1);
    assert_eq!(child.wait_exit(WAIT).code(), Some(3));
}

#[test]
fn missing_hello_times_out_with_exit_three() {
    let mut child = StdioChild::spawn(
        "timeout",
        &["--scripted-provider"],
        &[("NXA_STDIO_HELLO_TIMEOUT_MS", "100")],
    );
    assert_eq!(child.wait_exit(Duration::from_secs(5)).code(), Some(3));
}

#[test]
fn usage_errors_exit_two_with_empty_stdout() {
    let home = TempDir::new("usage");
    for args in [
        vec!["--stdio", "--unknown"],
        vec!["--stdio", "--config"],
        vec!["--stdio", "--network", "maybe"],
        vec!["--stdio", "--strict-tools", "--strict-tools"],
    ] {
        let output = Command::new(bin())
            .args(&args)
            .env("HOME", &home.path)
            .env("XDG_CONFIG_HOME", home.path.join("config"))
            .env_remove("NXA_CONFIG")
            .output()
            .expect("binary runs");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}: no protocol output");
        let stderr = String::from_utf8(output.stderr).expect("stderr utf-8");
        assert!(stderr.contains("usage:"), "{args:?}: {stderr}");
    }
}

#[test]
fn create_submit_events_and_snapshot_round_trip() {
    let mut child = StdioChild::spawn("run", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-1");
    let run = submit(&mut child, "submit-1", &session, "hello");

    let mut events = Vec::new();
    let mut approvals = 0;
    loop {
        let frame = child.next_frame(WAIT);
        if frame.get("kind").and_then(Value::as_str) == Some("event") {
            let event = frame.clone();
            if event["payload"]["type"] == "approval-required" {
                approvals += 1;
                let reply =
                    approve_notice(&mut child, &format!("approve-default-{approvals}"), &event);
                assert_eq!(reply, "accepted", "{event:?}");
            }
            let finished = event["payload"]["type"] == "run-finished";
            events.push(event);
            if finished {
                break;
            }
        }
    }
    let mut last = None;
    // The child merges a session's control and data events through one
    // ordered path, so raw arrival order is the runtime sequence order.
    for event in &events {
        assert_eq!(event["session"], session);
        assert_eq!(event["run"], run);
        let seq = event["seq"].as_u64().expect("event sequence");
        if let Some(previous) = last {
            assert!(
                seq > previous,
                "per-run sequence must increase: {seq} after {previous}"
            );
        }
        last = Some(seq);
    }
    assert_eq!(
        events.last().expect("terminal")["payload"]["type"],
        "run-finished"
    );
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "completed"
    );

    child.send_value(&request(
        "snapshot-1",
        "snapshot",
        json!({
            "request": "req-snapshot-1",
            "run": run,
        }),
    ));
    let reply = child.wait_for_reply("snapshot-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(reply["result"]["lifecycle"], "finalized");
    assert_eq!(reply["result"]["outcome"], "completed");
    assert_eq!(reply["result"]["session"], session);
    assert_eq!(reply["result"]["run"], run);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn session_without_model_accepts_create_and_rejects_submit_without_a_run() {
    let mut child = StdioChild::spawn("no-model", &[], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-no-model");
    child.send_value(&request(
        "submit-no-model",
        "submit",
        json!({
            "session": session,
            "request": "req-no-model",
            "input": "hello",
            "profile": "stdio-test",
        }),
    ));
    let reply = child.wait_for_reply("submit-no-model", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "invalid-input", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "no model configured: add a model",
        "{reply:?}"
    );
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        panic!("submit without a model produced a frame: {frame:?}");
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn scripted_provider_still_accepts_a_session_without_model() {
    let mut child = StdioChild::spawn("scripted-no-model", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-scripted-no-model");
    let run = submit(&mut child, "submit-scripted-no-model", &session, "hello");
    let mut approvals = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
                && frame.get("run").and_then(Value::as_str) == Some(run.as_str())
        });
        if event["payload"]["type"] == "approval-required" {
            approvals += 1;
            let reply =
                approve_notice(&mut child, &format!("approve-scripted-{approvals}"), &event);
            assert_eq!(reply, "accepted", "{event:?}");
        }
        if event["payload"]["type"] == "run-finished" {
            assert_eq!(event["payload"]["outcome"], "completed", "{event:?}");
            break;
        }
    }
    assert!(approvals > 0, "the scripted run exercised its tool turn");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn flood_events_arrive_in_sequence_order_with_terminal_last() {
    let mut child = StdioChild::spawn("flood-order", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-flood-order");
    let run = submit(&mut child, "submit-flood-order", &session, "flood");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = None;
    loop {
        let frame = child
            .next_frame_or_eof(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|| panic!("stdout ended before the terminal\n{}", child.stderr()));
        if frame.get("kind").and_then(Value::as_str) != Some("event") {
            continue;
        }
        if frame.get("run").and_then(Value::as_str) != Some(run.as_str()) {
            continue;
        }
        let seq = frame["seq"].as_u64().expect("event sequence");
        if let Some(previous) = last {
            assert!(
                seq > previous,
                "flood event order is not increasing: seq {seq} after {previous}"
            );
        }
        last = Some(seq);
        if frame["payload"]["type"] == "run-finished" {
            assert_eq!(frame["payload"]["outcome"], "completed", "{frame:?}");
            break;
        }
    }
    let terminal = last.expect("at least one event");
    assert!(
        terminal > 0,
        "the flood run has data events before the terminal"
    );
    while let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        if frame.get("kind").and_then(Value::as_str) == Some("event")
            && frame.get("run").and_then(Value::as_str) == Some(run.as_str())
        {
            panic!("event after terminal: {frame:?}");
        }
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn approval_denial_and_approval_reach_the_runtime() {
    let mut child = StdioChild::spawn("approval", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-approval");
    let denied_run = submit(&mut child, "submit-deny", &session, "deny-tool");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], denied_run);
    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();
    child.send_value(&request(
        "deny-1",
        "deny",
        json!({
            "request": "req-deny-1",
            "run": denied_run,
            "call": call,
            "approval": approval,
        }),
    ));
    assert_eq!(child.wait_for_reply("deny-1", WAIT)["reply"], "accepted");
    let mut denied_status = None;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "tool-finished" && event["payload"]["call"] == call {
            denied_status = event["payload"]["outcome"]["status"]
                .as_str()
                .map(str::to_owned);
        }
        if event["payload"]["type"] == "run-finished" {
            assert_eq!(event["payload"]["outcome"], "completed");
            break;
        }
    }
    assert_eq!(denied_status.as_deref(), Some("Denied"));

    let approved_run = submit(&mut child, "submit-approve", &session, "approve-tool");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], approved_run);
    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();
    child.send_value(&request(
        "approve-1",
        "approve",
        json!({
            "request": "req-approve-1",
            "run": approved_run,
            "call": call,
            "approval": approval,
        }),
    ));
    assert_eq!(child.wait_for_reply("approve-1", WAIT)["reply"], "accepted");
    let mut approved_status = None;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "tool-finished" && event["payload"]["call"] == call {
            approved_status = event["payload"]["outcome"]["status"]
                .as_str()
                .map(str::to_owned);
        }
        if event["payload"]["type"] == "run-finished" {
            assert_eq!(event["payload"]["outcome"], "completed");
            break;
        }
    }
    assert_eq!(approved_status.as_deref(), Some("Succeeded"));
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn cancel_stops_an_active_run() {
    let mut child = StdioChild::spawn("cancel", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-cancel");
    let run = submit(&mut child, "submit-cancel", &session, "cancel-tool");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    child.send_value(&request(
        "cancel-1",
        "cancel",
        json!({
            "request": "req-cancel-1",
            "run": run,
        }),
    ));
    assert_eq!(child.wait_for_reply("cancel-1", WAIT)["reply"], "accepted");
    let finished = child.wait_for_event("run-finished", WAIT);
    assert_eq!(finished["payload"]["outcome"], "cancelled");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn frame_too_large_invalid_json_and_truncated_frames_fail_protocol() {
    {
        let mut child = StdioChild::spawn("too-large", &["--scripted-provider"], &[]);
        child.handshake();
        let mut huge = vec![b'x'; nxa_wire::MAX_FRAME_BYTES];
        huge.push(b'\n');
        child.send_raw(&huge);
        let error = child.wait_for_kind("protocol-error", WAIT);
        assert_eq!(error["code"], "frame-too-large");
        assert_eq!(child.wait_exit(WAIT).code(), Some(3));
    }
    {
        let mut child = StdioChild::spawn("invalid-json", &["--scripted-provider"], &[]);
        child.handshake();
        child.send_raw(b"not-json\n");
        let error = child.wait_for_kind("protocol-error", WAIT);
        assert_eq!(error["code"], "invalid-frame");
        assert_eq!(child.wait_exit(WAIT).code(), Some(3));
    }
    {
        let mut child = StdioChild::spawn("truncated", &["--scripted-provider"], &[]);
        child.handshake();
        child.send_raw(br#"{"v":1,"kind":"hello""#);
        child.close_stdin();
        let error = child.wait_for_kind("protocol-error", WAIT);
        assert_eq!(error["code"], "invalid-frame");
        assert_eq!(child.wait_exit(WAIT).code(), Some(3));
    }
}

#[test]
fn duplicate_in_flight_ids_and_unknown_operations_are_rejected() {
    let mut child = StdioChild::spawn("duplicate", &["--scripted-provider"], &[]);
    child.handshake();
    let first = serde_json::to_string(&request("duplicate-id", "session.create", json!({})))
        .expect("request encodes");
    let mut both = first.clone().into_bytes();
    both.push(b'\n');
    both.extend_from_slice(first.as_bytes());
    both.push(b'\n');
    child.send_raw(&both);
    let mut replies = Vec::new();
    while replies.len() < 2 {
        let reply = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("reply")
                && frame.get("id").and_then(Value::as_str) == Some("duplicate-id")
        });
        replies.push(reply);
    }
    let accepted = replies
        .iter()
        .filter(|reply| reply["reply"] == "accepted")
        .count();
    let duplicates = replies
        .iter()
        .filter(|reply| {
            reply
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                == Some("duplicate-request")
        })
        .count();
    assert_eq!(accepted, 1, "{replies:?}");
    assert_eq!(duplicates, 1, "{replies:?}");

    child.send_value(&request("unknown-id", "does.not.exist", json!({})));
    let reply = child.wait_for_reply("unknown-id", WAIT);
    assert_eq!(reply["reply"], "rejected");
    assert_eq!(reply["error"]["code"], "unsupported");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn stdin_eof_cancels_an_active_run_and_exits_zero() {
    let mut child = StdioChild::spawn("eof", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-eof");
    let _run = submit(&mut child, "submit-eof", &session, "eof-tool");
    let _notice = child.wait_for_event("approval-required", WAIT);
    child.close_stdin();
    assert_eq!(child.wait_exit(Duration::from_secs(8)).code(), Some(0));
    let mut finished = Vec::new();
    while let Some(frame) = child.next_frame_or_eof(Duration::from_secs(1)) {
        if frame.get("kind").and_then(Value::as_str) == Some("event")
            && frame["payload"]["type"] == "run-finished"
        {
            finished.push(frame);
        }
    }
    for event in finished {
        assert_ne!(
            event["payload"]["outcome"], "completed",
            "EOF must not fabricate a successful terminal event"
        );
    }
}

#[test]
fn stalled_stdout_is_detected_and_exits_one() {
    let mut child = StdioChild::spawn(
        "stall",
        &["--scripted-provider"],
        &[("NXA_STDIO_STALL_TIMEOUT_MS", "200")],
    );
    child.handshake();
    let session = create_session(&mut child, "create-stall");
    child.pause_reading();
    child.send_value(&request(
        "submit-flood",
        "submit",
        json!({
            "session": session,
            "request": "req-flood",
            "input": "flood",
            "profile": "stdio-test",
        }),
    ));
    assert_eq!(child.wait_exit(Duration::from_secs(6)).code(), Some(1));
}

#[test]
fn history_list_restore_and_second_process_lock() {
    let history = TempDir::new("history-store");
    let history_arg = history.path.to_str().expect("history path");
    let mut child = StdioChild::spawn(
        "history",
        &["--scripted-provider", "--history", history_arg],
        &[],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("history"))
    );
    let session = create_session(&mut child, "create-history");
    let _run = submit(&mut child, "submit-history", &session, "history-run");
    let mut approvals = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "approval-required" {
            approvals += 1;
            let reply = approve_notice(&mut child, &format!("approve-history-{approvals}"), &event);
            assert_eq!(reply, "accepted", "{event:?}");
        }
        if event["payload"]["type"] == "run-finished" {
            break;
        }
    }

    child.send_value(&request(
        "list-1",
        "history.list",
        json!({ "request": "req-list-1", "limit": 10 }),
    ));
    let listed = child.wait_for_reply("list-1", WAIT);
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata page");
    assert!(
        sessions
            .iter()
            .any(|metadata| metadata["session"] == session),
        "{sessions:?}"
    );

    child.send_value(&request(
        "restore-1",
        "history.restore",
        json!({ "request": "req-restore-1", "session": session }),
    ));
    let restored = child.wait_for_reply("restore-1", WAIT);
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    assert_eq!(restored["result"]["restored_session"], session);

    let second = Command::new(bin())
        .args(["--stdio", "--scripted-provider", "--history", history_arg])
        .env("HOME", &child._home.path)
        .env("XDG_CONFIG_HOME", child._home.path.join("config"))
        .env_remove("NXA_CONFIG")
        .output()
        .expect("second child runs");
    assert_eq!(second.status.code(), Some(1));
    let line = String::from_utf8(second.stdout)
        .expect("stdout utf-8")
        .lines()
        .next()
        .expect("startup protocol error")
        .to_owned();
    let frame: Value = serde_json::from_str(&line).expect("startup frame is JSON");
    assert_eq!(frame["kind"], "protocol-error");
    assert_eq!(frame["code"], "startup-failed");

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
