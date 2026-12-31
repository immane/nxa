#![forbid(unsafe_code)]

//! End-to-end coverage for `nxa-headless --stdio`.
//!
//! Every child runs with an isolated `HOME`/`XDG_CONFIG_HOME` so no user
//! configuration is read. Every wait is bounded; a stuck child is killed and
//! the test fails with the captured stderr.

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

const WAIT: Duration = Duration::from_secs(10);
#[cfg(any(target_os = "macos", target_os = "linux"))]
const UNSUPPORTED_STORE_LAYOUT: &str =
    "unsupported session store layout; back up and reset the store";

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
    deferred: VecDeque<(Map<String, Value>, String)>,
    last_raw: Option<String>,
    _home: Arc<TempDir>,
}

impl StdioChild {
    fn spawn(label: &str, args: &[&str], envs: &[(&str, &str)]) -> Self {
        let home = Arc::new(TempDir::new(label));
        Self::spawn_with_home(home, args, envs)
    }

    fn spawn_in(home: &Arc<TempDir>, args: &[&str], envs: &[(&str, &str)]) -> Self {
        Self::spawn_with_home(Arc::clone(home), args, envs)
    }

    fn spawn_with_home(home: Arc<TempDir>, args: &[&str], envs: &[(&str, &str)]) -> Self {
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        let local_app_data = {
            let local = home.path.join(r"AppData\Local");
            std::fs::create_dir_all(&local).expect("synthetic local app data");
            std::fs::create_dir_all(home.path.join(r"AppData\Roaming"))
                .expect("synthetic roaming app data");
            local
        };
        let mut command = Command::new(bin());
        command
            .args(["--stdio"])
            .args(args)
            .env("HOME", &home.path)
            .env("XDG_CONFIG_HOME", home.path.join("config"))
            .env("XDG_DATA_HOME", home.path.join("data"))
            .env_remove("NXA_CONFIG");
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        command
            .env("USERPROFILE", &home.path)
            .env("LOCALAPPDATA", &local_app_data)
            .env("APPDATA", home.path.join(r"AppData\Roaming"));
        command
            .env_remove("DOCKER_HOST")
            .env_remove("DOCKER_CONTEXT")
            .env_remove("DOCKER_TLS_VERIFY")
            .env_remove("DOCKER_CERT_PATH")
            .env_remove("DOCKER_CONFIG")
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
            last_raw: None,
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
        self.next_raw_or_eof(timeout).map(|(frame, raw)| {
            self.last_raw = Some(raw);
            frame
        })
    }

    fn next_raw_or_eof(&mut self, timeout: Duration) -> Option<(Map<String, Value>, String)> {
        if let Some(frame) = self.deferred.pop_front() {
            return Some(frame);
        }
        let frames = self.frames.as_ref().expect("frame reader is installed");
        match frames.recv_timeout(timeout) {
            Ok(StreamEvent::Frame(line)) => {
                let value: Value =
                    serde_json::from_str(line.trim()).expect("child writes valid JSON frames");
                Some((value.as_object().expect("frame is an object").clone(), line))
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
            let Some((frame, raw)) =
                self.next_raw_or_eof(deadline.saturating_duration_since(Instant::now()))
            else {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("stdout ended before the expected frame\n{}", self.stderr());
            };
            if predicate(&frame) {
                while let Some(frame) = skipped.pop_back() {
                    self.deferred.push_front(frame);
                }
                self.last_raw = Some(raw);
                return frame;
            }
            skipped.push_back((frame, raw));
        }
    }

    fn last_raw_frame(&self) -> &str {
        self.last_raw.as_deref().expect("a frame was read")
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

fn collect_run_events(child: &mut StdioChild, run: &str) -> Vec<Map<String, Value>> {
    let mut events = Vec::new();
    loop {
        let frame = child.next_frame(WAIT);
        if frame.get("kind").and_then(Value::as_str) != Some("event")
            || frame.get("run").and_then(Value::as_str) != Some(run)
        {
            continue;
        }
        let terminal = frame["payload"]["type"] == "run-finished";
        events.push(frame);
        if terminal {
            return events;
        }
    }
}

#[cfg(unix)]
fn diagnostics_status(child: &mut StdioChild, id: &str) -> bool {
    child.send_value(&request(id, "diagnostics.status", json!({})));
    let reply = child.wait_for_reply(id, WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    reply["result"]["write_failed"]
        .as_bool()
        .expect("diagnostics.status reports write_failed")
}

#[test]
fn local_reasoning_flag_controls_reasoning_events() {
    for (label, extra, expected) in [
        ("reasoning-off", Vec::new(), false),
        ("reasoning-on", vec!["--local-reasoning"], true),
    ] {
        let mut args = vec!["--scripted-provider"];
        args.extend(extra);
        let mut child = StdioChild::spawn(label, &args, &[]);
        child.handshake();
        let session = create_session(&mut child, &format!("create-{label}"));
        let run = submit(
            &mut child,
            &format!("submit-{label}"),
            &session,
            "reasoning",
        );
        let events = collect_run_events(&mut child, &run);
        let saw_reasoning = events
            .iter()
            .any(|event| event["payload"]["type"] == "assistant-reasoning");
        assert_eq!(
            saw_reasoning, expected,
            "{label} reasoning visibility must follow --local-reasoning"
        );
        assert_eq!(
            events.last().expect("terminal")["payload"]["outcome"],
            "completed",
            "{label} run still completes"
        );
        child.close_stdin();
        assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    }
}

#[cfg(unix)]
#[test]
fn diagnostics_log_flag_writes_private_file_and_reports_status() {
    use std::os::unix::fs::PermissionsExt;

    let directory = TempDir::new("diagnostics");
    let path = directory.path.join("runtime.log");
    let path_arg = path.to_str().expect("UTF-8 temporary path");
    let mut child = StdioChild::spawn(
        "diagnostics",
        &["--scripted-provider", "--diagnostics-log", path_arg],
        &[],
    );
    child.handshake();
    let session = create_session(&mut child, "create-diagnostics");
    let run = submit(&mut child, "submit-diagnostics", &session, "reasoning");
    collect_run_events(&mut child, &run);
    assert!(!diagnostics_status(&mut child, "status-diagnostics"));

    let metadata = std::fs::metadata(&path).expect("diagnostics log exists after the run");
    assert_eq!(metadata.permissions().mode() & 0o077, 0, "0600 log file");
    let text = std::fs::read_to_string(&path).expect("diagnostics log is text");
    assert!(text.contains("nxa-runtime:"), "{text}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(unix)]
#[test]
fn unwritable_diagnostics_log_reports_failure_but_the_run_completes() {
    let directory = TempDir::new("diagnostics-bad");
    let not_a_directory = directory.path.join("not-a-directory");
    std::fs::write(&not_a_directory, b"file").expect("placeholder file");
    let path = not_a_directory.join("runtime.log");
    let path_arg = path.to_str().expect("UTF-8 temporary path");
    let mut child = StdioChild::spawn(
        "diagnostics-bad",
        &["--scripted-provider", "--diagnostics-log", path_arg],
        &[],
    );
    child.handshake();
    let session = create_session(&mut child, "create-diagnostics-bad");
    let run = submit(&mut child, "submit-diagnostics-bad", &session, "reasoning");
    let events = collect_run_events(&mut child, &run);
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "completed",
        "a failed diagnostics sink never fails the run"
    );
    assert!(diagnostics_status(&mut child, "status-diagnostics-bad"));
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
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
        "submit-model",
        "submit-read-only",
        "helpers-late-model-v1",
        "skills",
        "skills-catalog",
        "project-complete",
        "cancel",
        "approvals",
        "snapshot",
        "steer-v1",
        "execution-report-v1",
    ] {
        assert!(capabilities.contains(expected), "{capabilities:?}");
    }
    assert!(
        !capabilities.contains("history"),
        "history is only advertised with --history"
    );
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    assert!(
        capabilities.contains("task-views-v1"),
        "the internal task-view build advertises the capability: {capabilities:?}"
    );
    #[cfg(not(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    )))]
    assert!(
        !capabilities.contains("task-views-v1"),
        "default and unsupported builds omit the internal capability: {capabilities:?}"
    );
    assert_eq!(ready["limits"]["max_frame_bytes"], 1_048_576_u64);
    assert_eq!(ready["limits"]["max_pending_requests"], 64);
    assert_eq!(ready["limits"]["max_sessions"], 8);
    assert_eq!(
        ready["workspace"]["root"],
        Value::Null,
        "no --tools-root reports a null workspace"
    );
    assert_eq!(
        ready["workspace"]["execution"], "local",
        "ready reports the execution mode"
    );
    assert_eq!(
        ready["execution"],
        json!({"backend": "none", "permission_mode": null}),
        "tool-free ready reports the resolved execution"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn read_only_submit_denies_mutation_without_an_approval_prompt() {
    let mut child = StdioChild::spawn("read-only", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create");
    child.send_value(&request(
        "plan",
        "submit",
        json!({
            "session": session,
            "request": "plan-request",
            "input": "approval",
            "profile": "default",
            "read_only": true,
        }),
    ));
    let mut accepted = false;
    let mut terminal = false;
    let mut denied = false;
    while !accepted || !terminal {
        let frame = child.next_frame(WAIT);
        if frame["kind"] == "reply" {
            assert_eq!(frame["id"], "plan");
            assert_eq!(frame["reply"], "accepted");
            accepted = true;
            continue;
        }
        assert_eq!(frame["session"], session);
        let payload = &frame["payload"];
        match payload["type"].as_str().expect("event type") {
            "approval-required" => panic!("read-only runs cannot prompt for approval"),
            "tool-started" => assert_ne!(payload["tool"], "host_write"),
            "tool-finished" if payload["outcome"]["status"] == "Denied" => {
                assert_eq!(payload["outcome"]["effect"], "NotStarted");
                denied = true;
            }
            "run-finished" => terminal = true,
            _ => {}
        }
    }
    assert!(denied);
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
        vec!["--stdio", "--execution", "remote"],
        vec![
            "--stdio",
            "--execution",
            "container",
            "--execution",
            "local",
        ],
        vec!["--stdio", "--strict-tools", "--strict-tools"],
        vec!["--stdio", "--permission-mode"],
        vec!["--stdio", "--permission-mode", "Strict"],
        vec!["--stdio", "--permission-mode", "auto"],
        vec![
            "--stdio",
            "--permission-mode",
            "development",
            "--permission-mode",
            "development",
        ],
        vec!["--stdio", "--history", ".", "--history-default"],
        vec!["--stdio", "--history-default", "--history", "."],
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

/// Runs `--stdio` far enough to capture a startup failure.
fn startup_output(label: &str, args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
    let home = TempDir::new(label);
    let mut command = Command::new(bin());
    command
        .args(["--stdio"])
        .args(args)
        .env("HOME", &home.path)
        .env("XDG_CONFIG_HOME", home.path.join("config"))
        .env("XDG_DATA_HOME", home.path.join("data"))
        .env_remove("NXA_CONFIG");
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        let local = home.path.join(r"AppData\Local");
        std::fs::create_dir_all(&local).expect("synthetic local app data");
        std::fs::create_dir_all(home.path.join(r"AppData\Roaming"))
            .expect("synthetic roaming app data");
        command
            .env("USERPROFILE", &home.path)
            .env("LOCALAPPDATA", &local)
            .env("APPDATA", home.path.join(r"AppData\Roaming"));
    }
    command
        .env_remove("DOCKER_HOST")
        .env_remove("DOCKER_CONTEXT")
        .env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env_remove("DOCKER_CONFIG");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("binary runs")
}

fn assert_startup_failure(output: &std::process::Output, message: &str) {
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "stderr: {stderr}");
    let line = String::from_utf8(output.stdout.clone())
        .expect("stdout utf-8")
        .lines()
        .next()
        .expect("startup protocol error")
        .to_owned();
    let frame: Value = serde_json::from_str(&line).expect("startup frame is JSON");
    assert_eq!(frame["kind"], "protocol-error");
    assert_eq!(frame["code"], "startup-failed");
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|value| value.contains(message)),
        "startup message: {frame:?}"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn sibling_migration_lock(store: &std::path::Path) -> PathBuf {
    let mut name = store
        .file_name()
        .expect("store directory has a name")
        .to_owned();
    name.push(".migration.lock");
    store.with_file_name(name)
}

#[cfg(all(unix, feature = "container"))]
fn fake_docker(label: &str, image_id: &str) -> TempDir {
    use std::os::unix::fs::PermissionsExt;

    let directory = TempDir::new(label);
    let docker = directory.path.join("docker");
    std::fs::write(
        &docker,
        format!(
            "#!/bin/sh\n             if [ \"$1\" = context ] && [ \"$2\" = inspect ]; then\n               printf '%s\\n' 'unix:///var/run/docker.sock'\n               exit 0\n             fi\n             if [ \"$1\" = image ] && [ \"$2\" = inspect ]; then\n               printf '%s\\n' '{image_id}'\n               exit 0\n             fi\n             exit 1\n"
        ),
    )
    .expect("fake docker script");
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o700))
        .expect("fake docker executable");
    // Workspace-wide feature unification selects the companion transport.
    // Exercise the same resolution and preparation failures in that build.
    let peer = directory.path.join("backend");
    std::fs::write(
        &peer,
        r#"#!/bin/sh
while IFS= read -r frame; do
    case "$frame" in
        *'"hello"'*) reply='{"ready":{"version":1,"capability":"container.lifecycle-v1"}}' ;;
        *'"resolve"'*) reply='{"resolved":{"image":"IMAGE_ID"}}' ;;
        *) reply='"refused"' ;;
    esac
    printf '%s,%s]\n' "${frame%%,*}" "$reply"
done
"#
        .replace("IMAGE_ID", image_id),
    )
    .unwrap();
    std::fs::set_permissions(peer, std::fs::Permissions::from_mode(0o700)).unwrap();
    directory
}

#[test]
fn container_startup_requires_a_workspace() {
    let output = startup_output(
        "container-no-root",
        &[
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(
        &output,
        "container execution requires an available workspace",
    );
}

#[test]
fn container_startup_refuses_strict_tools() {
    let root = TempDir::new("container-strict");
    let root = root.path.to_str().expect("utf-8 root");
    let output = startup_output(
        "container-strict",
        &[
            "--tools-root",
            root,
            "--strict-tools",
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(
        &output,
        "container execution cannot be combined with --strict-tools",
    );
}

#[cfg(not(feature = "container"))]
#[test]
fn container_startup_requires_the_feature() {
    let root = TempDir::new("container-feature");
    let root = root.path.to_str().expect("utf-8 root");
    let output = startup_output(
        "container-feature",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(&output, "container execution is not enabled in this build");

    let settings = TempDir::new("container-feature-default");
    let base = settings.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .expect("base settings write");
    let output = startup_output(
        "container-feature-default",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root,
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(&output, "container execution is not enabled in this build");
}

#[cfg(all(unix, feature = "container"))]
#[test]
fn container_startup_rejects_a_non_digest_local_image() {
    let root = TempDir::new("container-digest");
    let docker = fake_docker("container-digest-docker", "sha256:not-a-digest");
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root = root.path.to_str().expect("utf-8 root");
    let output = startup_output(
        "container-digest",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    assert_startup_failure(&output, "container image resolution failed");
}

#[cfg(all(unix, feature = "container"))]
#[test]
fn container_preparation_failure_rejects_session_create_as_unavailable() {
    let root = TempDir::new("container-prep-failure");
    let docker = fake_docker(
        "container-prep-failure-docker",
        &format!("sha256:{}", "b".repeat(64)),
    );
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root = root.path.to_str().expect("utf-8 root");
    let mut child = StdioChild::spawn(
        "container-prep-failure",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    child.handshake();
    child.send_value(&request(
        "create-container-failure",
        "session.create",
        json!({}),
    ));
    let reply = child.wait_for_reply("create-container-failure", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "unavailable", "{reply:?}");
    assert_eq!(reply["error"]["code"], "session-create-failed", "{reply:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    let stderr = child.stderr();
    assert!(
        stderr.contains("container environment preparation failed"),
        "stderr: {stderr}"
    );
}

#[cfg(all(unix, feature = "container"))]
#[test]
fn ready_reports_container_execution() {
    let root = TempDir::new("container-ready");
    let docker = fake_docker(
        "container-ready-docker",
        &format!("sha256:{}", "a".repeat(64)),
    );
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root = root.path.to_str().expect("utf-8 root");
    let mut child = StdioChild::spawn(
        "container-ready",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["workspace"]["execution"], "container");
    assert_eq!(
        ready["execution"],
        json!({"backend": "container", "permission_mode": null}),
        "container ready reports no local permission mode"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(all(unix, feature = "container"))]
#[test]
fn launch_default_container_is_not_downgraded_to_local() {
    let root = TempDir::new("container-default-ready");
    let docker = fake_docker(
        "container-default-ready-docker",
        &format!("sha256:{}", "c".repeat(64)),
    );
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root_arg = root.path.to_str().expect("utf-8 root");
    let settings = TempDir::new("container-default-settings");
    let base = settings.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .expect("base settings write");
    let mut child = StdioChild::spawn(
        "container-default-ready",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root_arg,
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["workspace"]["execution"], "container");
    assert_eq!(
        ready["execution"],
        json!({"backend": "container", "permission_mode": null})
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

/// Opt-in real container session. Set both image variables to locally cached
/// references and run explicitly:
/// `NXA_TEST_GATEWAY_IMAGE=... NXA_TEST_WORKLOAD_IMAGE=... cargo test -p nxa-headless --features container --test stdio -- --ignored container_session_runs_host_exec`
#[cfg(all(unix, feature = "container"))]
#[test]
#[ignore = "requires Docker and locally cached gateway/workload images"]
fn container_session_runs_host_exec() {
    let (Ok(gateway), Ok(workload)) = (
        std::env::var("NXA_TEST_GATEWAY_IMAGE"),
        std::env::var("NXA_TEST_WORKLOAD_IMAGE"),
    ) else {
        eprintln!("set NXA_TEST_GATEWAY_IMAGE and NXA_TEST_WORKLOAD_IMAGE");
        return;
    };
    let root = TempDir::new("container-session");
    let root_str = root.path.to_str().expect("utf-8 root");
    let mut child = StdioChild::spawn(
        "container-session",
        &[
            "--scripted-provider",
            "--tools-root",
            root_str,
            "--execution",
            "container",
            "--gateway-image",
            &gateway,
            "--workload-image",
            &workload,
        ],
        &[],
    );
    child.handshake();
    let session = create_session(&mut child, "create-container");
    let run = submit(&mut child, "submit-container", &session, "container-exec");
    let mut executed = false;
    loop {
        let frame = child.next_frame(WAIT);
        if frame.get("kind").and_then(Value::as_str) != Some("event")
            || frame.get("run").and_then(Value::as_str) != Some(run.as_str())
        {
            continue;
        }
        match frame["payload"]["type"].as_str() {
            Some("approval-required") => {
                let reply = approve_notice(&mut child, "approve-container", &frame);
                assert_eq!(reply, "accepted");
            }
            Some("tool-finished")
                if frame["payload"]["call"]
                    .as_str()
                    .is_some_and(|call| !call.is_empty()) =>
            {
                executed = true;
            }
            Some("run-finished") => {
                assert_eq!(frame["payload"]["outcome"], "completed");
                break;
            }
            _ => {}
        }
    }
    assert!(executed, "the container host_exec tool finished");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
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
fn steer_stages_for_owned_active_run_and_delivers_user_steered() {
    let mut child = StdioChild::spawn("steer", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-steer");
    let other = create_session(&mut child, "create-steer-other");
    let run = submit(&mut child, "submit-steer", &session, "hello");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    assert_eq!(notice["session"], session);

    let stale_cases = [
        (
            "steer-foreign-session",
            json!({
                "session": &other,
                "run": &run,
                "request": "req-steer-foreign-session",
                "text": "wrong session",
            }),
        ),
        (
            "steer-unknown-run",
            json!({
                "session": &session,
                "run": "run-never-started",
                "request": "req-steer-unknown-run",
                "text": "wrong run",
            }),
        ),
    ];
    for (id, fields) in stale_cases {
        let reply = send_reply(&mut child, id, "steer", fields);
        assert_target_reply(&reply, "stale", "unknown-target");
        assert!(reply.get("result").is_none(), "{reply:?}");
    }

    for (id, text) in [
        ("steer-empty", String::new()),
        (
            "steer-oversize",
            "x".repeat(nxa_core::commands::MAX_INPUT_BYTES + 1),
        ),
    ] {
        let reply = send_reply(
            &mut child,
            id,
            "steer",
            json!({
                "session": &session,
                "run": &run,
                "request": format!("req-{id}"),
                "text": text,
            }),
        );
        assert_eq!(reply["reply"], "rejected", "{id}: {reply:?}");
        assert_eq!(
            reply["error"]["category"], "invalid-input",
            "{id}: {reply:?}"
        );
        assert_eq!(
            reply["error"]["code"], "invalid-steer-request",
            "{id}: {reply:?}"
        );
        assert!(reply.get("result").is_none(), "{id}: {reply:?}");
    }

    let accepted = send_reply(
        &mut child,
        "steer-active",
        "steer",
        json!({
            "session": &session,
            "run": &run,
            "request": "req-steer-active",
            "text": "adjust course",
        }),
    );
    assert_eq!(accepted["reply"], "accepted", "{accepted:?}");
    assert!(
        accepted.get("result").is_none(),
        "accepted only stages steering: {accepted:?}"
    );

    // Still waiting for approval: staging must not publish UserSteered early.
    while let Some(frame) = child.next_frame_or_eof(Duration::from_millis(100)) {
        let kind = frame["payload"]["type"].as_str().unwrap_or_default();
        assert_ne!(kind, "user-steered", "{frame:?}");
        assert_ne!(kind, "run-finished", "{frame:?}");
    }

    assert_eq!(
        approve_notice(&mut child, "approve-steer", &notice),
        "accepted"
    );
    let mut delivered = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
                && frame.get("run").and_then(Value::as_str) == Some(run.as_str())
        });
        assert_eq!(event["session"], session);
        match event["payload"]["type"].as_str() {
            Some("user-steered") => {
                delivered += 1;
                assert_eq!(event["payload"]["id"], "req-steer-active");
                assert_eq!(event["payload"]["text"], "adjust course");
            }
            Some("run-finished") => {
                assert_eq!(event["payload"]["outcome"], "completed", "{event:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(
        delivered, 1,
        "steering is delivered once at a safe boundary"
    );

    let finished = send_reply(
        &mut child,
        "steer-finished",
        "steer",
        json!({
            "session": &session,
            "run": &run,
            "request": "req-steer-finished",
            "text": "too late",
        }),
    );
    assert_target_reply(&finished, "stale", "unknown-target");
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
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn history_list_already_open_restore_and_second_process_lock() {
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
        json!({ "target": session }),
    ));
    let restored = child.wait_for_reply("restore-1", WAIT);
    assert_target_reply(&restored, "rejected", "already-open");

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let mut other = StdioChild::spawn(
            "other-history",
            &["--scripted-provider", "--history", history_arg],
            &[],
        );
        other.handshake();
        let reply = send_reply(
            &mut other,
            "busy-restore",
            "history.restore",
            json!({"target":session}),
        );
        assert_eq!(reply["reply"], "rejected", "{reply:?}");
        let listed = send_reply(
            &mut other,
            "still-visible",
            "history.list",
            json!({"request":"visible","limit":10}),
        );
        assert_eq!(listed["result"]["sessions"][0]["session"], session);
        other.close_stdin();
        assert_eq!(other.wait_exit(WAIT).code(), Some(0));
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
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
    }

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn shared_tui_history_lists_and_restores_only_the_current_project() {
    use nxa_core::store::StoredMessage;
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };

    let fixture = TempDir::new("shared-history-fixture");
    let workspace = fixture.path.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace directory");
    let config_path = fixture.path.join("config.json");
    let projects_path = fixture.path.join("server-projects.json");
    let mut catalog = nxa_config::projects::ProjectCatalog::default();
    let project = catalog
        .add("Workspace", &workspace)
        .expect("project admitted");
    catalog.save(&projects_path).expect("catalog saved");
    // The child's own catalog has the same ID but points at another workspace.
    let mut local_catalog = nxa_config::projects::ProjectCatalog::default();
    let unrelated = local_catalog.add("Unrelated", &fixture.path).unwrap();
    assert_eq!(unrelated.id, project.id);
    local_catalog
        .save(&nxa_config::projects::path_near_config(&config_path))
        .unwrap();
    let shared_directory = fixture.path.join("shared-store");
    let writer = nxa_session::DirectorySessionStore::open_unified(&shared_directory).unwrap();
    for (id, text) in [
        ("sess-shared-project", "shared project history"),
        ("sess-shared-second", "second project history"),
        ("sess-other-project", "other project history"),
    ] {
        let session = SessionId::new(id).expect("session id");
        let mut writer = writer
            .for_project(if id.starts_with("sess-shared-") {
                &project.id
            } else {
                "project-999"
            })
            .unwrap();
        let checkpoint = SessionCheckpoint::new(
            session.clone(),
            STORE_FORMAT_REVISION,
            1,
            vec![StoredMessage {
                source: "user".to_owned(),
                text: text.to_owned(),
                complete: true,
            }],
            "stdio-test",
        )
        .expect("checkpoint");
        writer
            .save_checkpoint(&checkpoint)
            .expect("checkpoint saved");
        let run = RunId::new(format!("run-{id}")).expect("run id");
        writer
            .append_source_record(
                &nxa_core::SourceRecord::new(
                    session,
                    1,
                    run,
                    ModelContextItem::user_text(text).expect("text item"),
                )
                .expect("source record"),
            )
            .expect("source appended");
    }
    let local_history = TempDir::new("shared-local-history");
    std::fs::write(local_history.path.join("session-store.json"), b"{}")
        .expect("local legacy marker is written");
    let shared_arg = shared_directory.to_str().expect("shared path");
    let workspace_arg = workspace.to_str().expect("workspace path");
    let config_arg = config_path.to_str().expect("config path");
    let local_arg = local_history.path.to_str().expect("local history path");
    let mut child = StdioChild::spawn(
        "shared-history-child",
        &[
            "--scripted-provider",
            "--history",
            local_arg,
            "--tools-root",
            workspace_arg,
            "--config",
            config_arg,
        ],
        &[
            ("NXA_TUI_SESSION_SOURCE", "shared"),
            ("NXA_TUI_SHARED_STORE", shared_arg),
            ("NXA_TUI_SHARED_PROJECTS", projects_path.to_str().unwrap()),
            ("NXA_TUI_SHARED_DEFAULT_PROJECT", ""),
        ],
    );
    child.handshake();
    let status = send_reply(&mut child, "status-local", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(
        status["result"]["legacy_present"], true,
        "local legacy status is independent of the selected shared source"
    );
    let first = send_reply(
        &mut child,
        "page-one",
        "history.list",
        json!({"request":"req-page-one","limit":1}),
    );
    assert_eq!(
        first["result"]["sessions"][0]["session"],
        "sess-shared-project"
    );
    let cursor = first["result"]["cursor"].as_str().expect("continuation");
    let second = send_reply(
        &mut child,
        "page-two",
        "history.list",
        json!({"request":"req-page-two","limit":1,"cursor":cursor}),
    );
    assert_eq!(
        second["result"]["sessions"][0]["session"],
        "sess-shared-second"
    );
    assert!(second["result"]["cursor"].is_null());
    let listed = send_reply(
        &mut child,
        "list-shared",
        "history.list",
        json!({ "request": "req-list-shared", "limit": 10 }),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert!(
        sessions
            .iter()
            .any(|metadata| metadata["session"] == "sess-shared-project"),
        "{sessions:?}"
    );
    assert!(
        !sessions
            .iter()
            .any(|metadata| metadata["session"] == "sess-other-project"),
        "another project's session must stay hidden: {sessions:?}"
    );

    let hidden = send_reply(
        &mut child,
        "restore-hidden",
        "history.restore",
        json!({ "target": "sess-other-project" }),
    );
    assert_target_reply(&hidden, "stale", "unknown-target");

    let restored = send_reply(
        &mut child,
        "restore-shared",
        "history.restore",
        json!({ "target": "sess-shared-project" }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    let history = restored["result"]["restored"]["restored_history"]
        .as_array()
        .expect("restored history");
    assert!(
        history
            .iter()
            .any(|item| item["type"] == "user-text" && item["text"] == "shared project history"),
        "{history:?}"
    );
    assert_eq!(
        writer
            .list_sessions(10)
            .expect("writer still owns its lock")
            .len(),
        3
    );

    std::fs::write(&projects_path, "invalid").unwrap();
    let degraded = send_reply(
        &mut child,
        "list-degraded",
        "history.list",
        json!({ "request": "req-list-degraded", "limit": 10 }),
    );
    assert_eq!(degraded["reply"], "rejected");
    let unavailable = send_reply(
        &mut child,
        "restore-unavailable",
        "history.restore",
        json!({ "target": "sess-other-project" }),
    );
    assert_eq!(unavailable["reply"], "rejected", "{unavailable:?}");
    assert_eq!(unavailable["error"]["code"], "history-unavailable");

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    drop(writer);
    assert!(!local_history.path.join("session-index.json").exists());
    let saved = nxa_session::DirectorySessionStore::open_unified(&shared_directory).unwrap();
    assert_eq!(
        saved
            .last_source_sequence(&SessionId::new("sess-shared-project").unwrap())
            .unwrap(),
        1
    );
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn legacy_history_layout_is_refused_without_modifying_files() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = TempDir::new("history-legacy-layout");
    let store = fixture.path.join("store");
    std::fs::create_dir(&store).expect("store directory");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o700))
        .expect("private store directory");
    let legacy_files: [(&str, &[u8]); 3] = [
        (
            "session-store.json",
            br#"{"revision":5,"sessions":[],"sentinel":"legacy-store"}"#,
        ),
        (
            "session-store.operations.jsonl",
            br#"{"revision":1,"kind":"intent","record":{"sentinel":"legacy-operation"}}"#,
        ),
        ("session-pending.json", br#"{"sentinel":"legacy-pending"}"#),
    ];
    for &(name, bytes) in &legacy_files {
        std::fs::write(store.join(name), bytes).expect("legacy fixture writes");
    }
    let before = snapshot_tree(&fixture.path);
    let store_arg = store.to_str().expect("store path");
    let output = startup_output("history-legacy-layout", &["--history", store_arg], &[]);
    assert_startup_failure(&output, UNSUPPORTED_STORE_LAYOUT);
    assert_eq!(
        snapshot_tree(&fixture.path),
        before,
        "the legacy store tree must stay unchanged"
    );
    assert!(
        !sibling_migration_lock(&store).exists(),
        "refusing a legacy layout must not create a sibling migration lock"
    );
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn shared_history_without_a_source_reports_unknown_targets_without_storage_errors() {
    let history = TempDir::new("history-no-source");
    let mut child = StdioChild::spawn(
        "shared-history-no-source",
        &[
            "--scripted-provider",
            "--history",
            history.path.to_str().unwrap(),
            "--tools-root",
            history.path.to_str().unwrap(),
        ],
        &[
            ("NXA_TUI_SESSION_SOURCE", "shared"),
            ("NXA_TUI_SHARED_STORE", ""),
            (
                "NXA_TUI_SHARED_DEFAULT_PROJECT",
                history.path.to_str().unwrap(),
            ),
        ],
    );
    child.handshake();
    let listed = send_reply(
        &mut child,
        "list-empty",
        "history.list",
        json!({"request":"req-empty","limit":10}),
    );
    assert_eq!(listed["reply"], "accepted");
    assert_eq!(listed["result"]["sessions"], json!([]));
    assert!(listed["result"].get("shared_unavailable").is_none());
    let unknown = send_reply(
        &mut child,
        "restore-unknown",
        "history.restore",
        json!({"target":"sess-unknown"}),
    );
    assert_target_reply(&unknown, "stale", "unknown-target");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn history_restore_creates_the_saved_session_and_reports_workspace() {
    let history = TempDir::new("history-restore-live");
    let tools = TempDir::new("history-restore-tools");
    let history_arg = history.path.to_str().expect("history path");
    let tools_arg = tools.path.to_str().expect("tools path");
    let canonical_root = std::fs::canonicalize(&tools.path)
        .expect("canonical tools root")
        .to_str()
        .expect("tools root is text")
        .to_owned();

    let mut child = StdioChild::spawn(
        "history-restore-first",
        &[
            "--scripted-provider",
            "--history",
            history_arg,
            "--tools-root",
            tools_arg,
        ],
        &[],
    );
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert_eq!(ready["workspace"]["root"], canonical_root.as_str());
    let status = send_reply(&mut child, "status-first", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(status["result"]["legacy_present"], false);

    let session = create_session(&mut child, "create-restored");
    let first_run = submit(&mut child, "submit-restored", &session, "history-restore");
    let mut approvals = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "approval-required" {
            approvals += 1;
            let reply =
                approve_notice(&mut child, &format!("approve-restored-{approvals}"), &event);
            assert_eq!(reply, "accepted", "{event:?}");
        }
        if event["payload"]["type"] == "run-finished" {
            break;
        }
    }

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    std::fs::write(history.path.join("session-store.json"), b"{}")
        .expect("legacy marker is written");
    let mixed = snapshot_tree(&history.path);
    let refused = startup_output(
        "history-restore-mixed",
        &[
            "--scripted-provider",
            "--history",
            history_arg,
            "--tools-root",
            tools_arg,
        ],
        &[],
    );
    assert_startup_failure(&refused, UNSUPPORTED_STORE_LAYOUT);
    assert_eq!(
        snapshot_tree(&history.path),
        mixed,
        "mixed legacy and revision-6 history must stay unchanged"
    );
    assert!(
        !sibling_migration_lock(&history.path).exists(),
        "refusing a mixed layout must not create a sibling migration lock"
    );
    std::fs::remove_file(history.path.join("session-store.json"))
        .expect("legacy marker is removed");

    let mut child = StdioChild::spawn(
        "history-restore-second",
        &[
            "--scripted-provider",
            "--history",
            history_arg,
            "--tools-root",
            tools_arg,
        ],
        &[],
    );
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert_eq!(ready["workspace"]["root"], canonical_root.as_str());
    let status = send_reply(&mut child, "status-second", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(status["result"]["legacy_present"], false);

    // The TUI creates a fresh slot on startup before the user asks to
    // restore. That slot must not claim an ID from the previous child.
    let fresh_session = create_session(&mut child, "create-after-restart");
    assert_ne!(fresh_session, session);

    let listed = send_reply(
        &mut child,
        "list-restored",
        "history.list",
        json!({ "request": "req-list-restored", "limit": 10 }),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    assert!(
        listed["result"]["sessions"]
            .as_array()
            .expect("session metadata page")
            .iter()
            .any(|metadata| metadata["session"] == session),
        "{listed:?}"
    );

    let restored = send_reply(
        &mut child,
        "restore-live",
        "history.restore",
        json!({ "target": session }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    assert_eq!(restored["result"]["session"], session);
    let history_items = restored["result"]["restored"]["restored_history"]
        .as_array()
        .expect("bounded restored history");
    assert!(
        history_items
            .iter()
            .any(|item| { item["type"] == "user-text" && item["text"] == "history-restore" }),
        "the earlier transcript is restored: {history_items:?}"
    );

    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    {
        assert!(
            restored["result"].get("task_views").is_none(),
            "restore never reports negotiated task views: {restored:?}"
        );
        let denied = send_reply(
            &mut child,
            "restore-task-inspect",
            "task.inspect",
            json!({ "session": session, "action": "list" }),
        );
        assert_eq!(denied["reply"], "rejected", "{denied:?}");
        assert_eq!(
            denied["error"]["category"], "unsupported-capability",
            "{denied:?}"
        );
        assert_eq!(
            denied["error"]["code"], "task-views-unavailable",
            "{denied:?}"
        );
    }
    let twice = send_reply(
        &mut child,
        "restore-twice",
        "history.restore",
        json!({ "target": session }),
    );
    assert_target_reply(&twice, "rejected", "already-open");
    let unknown = send_reply(
        &mut child,
        "restore-unknown",
        "history.restore",
        json!({ "target": "sess-unknown" }),
    );
    assert_target_reply(&unknown, "stale", "unknown-target");

    let second_run = submit(
        &mut child,
        "submit-after-restore",
        &session,
        "after restore",
    );
    assert_ne!(second_run, first_run, "restore does not replay a run");

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    assert!(
        !sibling_migration_lock(&history.path).exists(),
        "revision-6 store opens must not create a sibling migration lock"
    );
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn finish_scripted_run(child: &mut StdioChild, label: &str) {
    let mut approvals = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "approval-required" {
            approvals += 1;
            let reply = approve_notice(child, &format!("approve-{label}-{approvals}"), &event);
            assert_eq!(reply, "accepted", "{event:?}");
        }
        if event["payload"]["type"] == "run-finished" {
            break;
        }
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
fn snapshot_tree(root: &std::path::Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(root: &std::path::Path, path: &std::path::Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(path)
            .expect("tree entry")
            .map(|entry| entry.expect("tree entry").path())
            .collect();
        entries.sort();
        for entry in entries {
            let relative = entry.strip_prefix(root).expect("relative entry").to_owned();
            if entry.is_dir() {
                out.push((relative, Vec::new()));
                walk(root, &entry, out);
            } else {
                out.push((relative, std::fs::read(&entry).expect("tree file")));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn history_windows_list_restore_contention_and_delete() {
    let workspace = TempDir::new("win-history-workspace");
    let profile = Arc::new(TempDir::new("win-history-profile"));
    let workspace_arg = workspace.path.to_str().expect("workspace path");
    let args = [
        "--scripted-provider",
        "--history-default",
        "--strict-tools",
        "--tools-root",
        workspace_arg,
    ];
    let mut first = StdioChild::spawn_in(&profile, &args, &[]);
    first.handshake();
    let status = send_reply(&mut first, "status", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(status["result"]["legacy_present"], false);
    let imported = send_reply(&mut first, "import", "history.import", json!({}));
    assert_eq!(imported["reply"], "rejected", "{imported:?}");
    assert_eq!(
        imported["error"]["category"], "unsupported-capability",
        "{imported:?}"
    );
    assert_eq!(imported["error"]["code"], "migration-required");
    let first_session = create_session(&mut first, "create-first");
    let first_run = submit(&mut first, "submit-first", &first_session, "first prompt");
    finish_scripted_run(&mut first, "first");
    assert!(!first_run.is_empty());
    let restored_same = send_reply(
        &mut first,
        "restore-same",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_target_reply(&restored_same, "rejected", "already-open");
    let mut second = StdioChild::spawn_in(&profile, &args, &[]);
    second.handshake();
    let listed = send_reply(
        &mut second,
        "list-while-first",
        "history.list",
        json!({ "request": "req-list-while-first", "limit": 10 }),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    assert!(
        listed["result"]["sessions"]
            .as_array()
            .expect("session metadata")
            .iter()
            .any(|metadata| metadata["session"] == first_session),
        "{listed:?}"
    );
    let busy = send_reply(
        &mut second,
        "restore-busy",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_target_reply(&busy, "rejected", "session-busy");
    let second_session = create_session(&mut second, "create-second");
    let second_run = submit(
        &mut second,
        "submit-second",
        &second_session,
        "second prompt",
    );
    finish_scripted_run(&mut second, "second");
    let other_busy = send_reply(
        &mut first,
        "restore-other-busy",
        "history.restore",
        json!({ "target": second_session }),
    );
    assert_target_reply(&other_busy, "rejected", "session-busy");
    first.close_stdin();
    assert_eq!(first.wait_exit(WAIT).code(), Some(0));
    second.close_stdin();
    assert_eq!(second.wait_exit(WAIT).code(), Some(0));

    let mut third = StdioChild::spawn_in(&profile, &args, &[]);
    third.handshake();
    let listed = send_reply(
        &mut third,
        "list-both",
        "history.list",
        json!({ "request": "req-list-both", "limit": 10 }),
    );
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert_eq!(sessions.len(), 2, "{listed:?}");
    let restored = send_reply(
        &mut third,
        "restore-first",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    let restored_history = restored["result"]["restored"]["restored_history"]
        .as_array()
        .expect("restored history");
    assert!(
        restored_history
            .iter()
            .any(|item| item["type"] == "user-text" && item["text"] == "first prompt"),
        "{restored_history:?}"
    );
    let continued = submit(
        &mut third,
        "submit-continued",
        &first_session,
        "continued prompt",
    );
    assert_ne!(continued, first_run);
    finish_scripted_run(&mut third, "continued");
    let closed = send_reply(
        &mut third,
        "close-first",
        "session.close",
        json!({ "session": first_session }),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    let deleted = send_reply(
        &mut third,
        "delete-first",
        "history.delete",
        json!({ "target": first_session }),
    );
    assert_eq!(deleted["reply"], "accepted", "{deleted:?}");
    let listed = send_reply(
        &mut third,
        "list-after-delete",
        "history.list",
        json!({ "request": "req-list-after-delete", "limit": 10 }),
    );
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert_eq!(sessions.len(), 1, "{listed:?}");
    assert_eq!(sessions[0]["session"], second_session.as_str());
    third.close_stdin();
    assert_eq!(third.wait_exit(WAIT).code(), Some(0));

    let mut fourth = StdioChild::spawn_in(&profile, &args, &[]);
    fourth.handshake();
    let listed = send_reply(
        &mut fourth,
        "list-reopened",
        "history.list",
        json!({ "request": "req-list-reopened", "limit": 10 }),
    );
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert_eq!(sessions.len(), 1, "{listed:?}");
    assert_eq!(sessions[0]["session"], second_session.as_str());
    let stale = send_reply(
        &mut fourth,
        "restore-deleted",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_target_reply(&stale, "stale", "unknown-target");
    assert!(!second_run.is_empty());
    fourth.close_stdin();
    assert_eq!(fourth.wait_exit(WAIT).code(), Some(0));
}

#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn history_windows_legacy_layout_is_refused_without_changes() {
    let workspace = TempDir::new("win-history-legacy-workspace");
    let profile = Arc::new(TempDir::new("win-history-legacy-profile"));
    let workspace_arg = workspace.path.to_str().expect("workspace path");
    let args = [
        "--scripted-provider",
        "--history-default",
        "--strict-tools",
        "--tools-root",
        workspace_arg,
    ];
    let mut child = StdioChild::spawn_in(&profile, &args, &[]);
    child.handshake();
    let session = create_session(&mut child, "create-legacy");
    let _run = submit(&mut child, "submit-legacy", &session, "legacy baseline");
    finish_scripted_run(&mut child, "legacy");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    let sessions = profile.path.join(r"AppData\Local\nxa\sessions");
    let checkout: Vec<_> = std::fs::read_dir(&sessions)
        .expect("managed sessions root")
        .map(|entry| entry.expect("checkout entry").path())
        .collect();
    assert_eq!(checkout.len(), 1, "{checkout:?}");
    let checkout = &checkout[0];
    let owner = checkout.join("owner");
    std::fs::create_dir(&owner).expect("legacy owner directory");
    std::fs::write(owner.join("legacy.bin"), b"synthetic legacy sentinel")
        .expect("legacy sentinel");
    let before = snapshot_tree(checkout);

    let mut refused = StdioChild::spawn_in(&profile, &args, &[]);
    refused.send_value(&hello(1, 1));
    let error = refused.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "startup-failed");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("unsupported Windows")),
        "{error:?}"
    );
    assert_eq!(refused.wait_exit(WAIT).code(), Some(1));
    assert_eq!(snapshot_tree(checkout), before);
    assert_eq!(
        std::fs::read(owner.join("legacy.bin")).expect("legacy sentinel remains"),
        b"synthetic legacy sentinel"
    );

    let mut missing_root =
        StdioChild::spawn("win-history-missing-root", &["--history-default"], &[]);
    missing_root.send_value(&hello(1, 1));
    let error = missing_root.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "startup-failed");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("verified workspace")),
        "{error:?}"
    );
    assert_eq!(missing_root.wait_exit(WAIT).code(), Some(1));

    let output = startup_output(
        "win-history-explicit",
        &["--history", workspace_arg, "--scripted-provider"],
        &[],
    );
    assert_startup_failure(
        &output,
        "explicit session history paths are unavailable on Windows",
    );
}

fn send_reply(child: &mut StdioChild, id: &str, op: &str, fields: Value) -> Map<String, Value> {
    child.send_value(&request(id, op, fields));
    child.wait_for_reply(id, WAIT)
}

fn assert_target_reply(reply: &Map<String, Value>, expected: &str, code: &str) {
    assert_eq!(reply["reply"], expected, "{reply:?}");
    assert_eq!(reply["error"]["code"], code, "{reply:?}");
}

fn assert_reply(reply: &Map<String, Value>, expected: &str) {
    assert_eq!(reply["reply"], expected, "{reply:?}");
}

#[test]
fn unknown_run_targets_are_stale_and_replied_ids_can_be_reused() {
    let mut child = StdioChild::spawn("stale-unknown", &["--scripted-provider"], &[]);
    child.handshake();
    let _session = create_session(&mut child, "create-stale-unknown");
    let run = "run-never-started";
    let targets = [
        (
            "unknown-cancel",
            "cancel",
            json!({ "request": "req-unknown-cancel", "run": run }),
        ),
        (
            "unknown-approve",
            "approve",
            json!({
                "request": "req-unknown-approve",
                "run": run,
                "call": "call-unknown",
                "approval": "approval-unknown",
            }),
        ),
        (
            "unknown-deny",
            "deny",
            json!({
                "request": "req-unknown-deny",
                "run": run,
                "call": "call-unknown",
                "approval": "approval-unknown",
            }),
        ),
    ];
    for (id, op, fields) in targets {
        let reply = send_reply(&mut child, id, op, fields);
        assert_target_reply(&reply, "stale", "unknown-target");
    }
    assert!(
        child
            .next_frame_or_eof(Duration::from_millis(300))
            .is_none(),
        "stale targets must not start or emit anything"
    );

    // Reusing an id after its reply arrived is not a duplicate: the id is no
    // longer in flight and the new request is processed normally.
    child.send_value(&request("reused-id", "session.create", json!({})));
    let first = child.wait_for_reply("reused-id", WAIT);
    let first_session = session_of(&first);
    child.send_value(&request("reused-id", "session.create", json!({})));
    let second = child.wait_for_reply("reused-id", WAIT);
    let second_session = session_of(&second);
    assert_ne!(first_session, second_session, "{second:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn resolved_approval_is_stale_and_finished_run_targets_are_finalized() {
    let mut child = StdioChild::spawn("stale-resolved", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-stale-resolved");
    let run = submit(&mut child, "submit-stale-resolved", &session, "eof-block");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();

    let fields = json!({
        "request": "req-resolved",
        "run": run,
        "call": call,
        "approval": approval,
    });
    let approved = send_reply(&mut child, "approve-resolved", "approve", fields.clone());
    assert_eq!(approved["reply"], "accepted", "{approved:?}");

    // The tool now blocks until cancellation, so the approval stays resolved
    // while the run is still active.
    let mut events = vec![child.wait_for_event("tool-started", WAIT)];
    assert_eq!(events[0]["payload"]["call"], call);

    let reapprove = send_reply(&mut child, "approve-again", "approve", fields.clone());
    assert_reply(&reapprove, "stale");
    let deny_resolved = send_reply(&mut child, "deny-resolved", "deny", fields.clone());
    assert_reply(&deny_resolved, "stale");

    let cancelled = send_reply(
        &mut child,
        "cancel-resolved",
        "cancel",
        json!({ "request": "req-cancel-resolved", "run": run }),
    );
    assert_eq!(cancelled["reply"], "accepted", "{cancelled:?}");
    loop {
        let frame = child.next_frame(WAIT);
        if frame.get("kind").and_then(Value::as_str) != Some("event") {
            continue;
        }
        let terminal = frame["payload"]["type"] == "run-finished";
        events.push(frame);
        if terminal {
            break;
        }
    }
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "cancelled",
        "{events:?}"
    );
    let started = events
        .iter()
        .filter(|event| {
            event["payload"]["type"] == "tool-started" && event["payload"]["call"] == call
        })
        .count();
    assert_eq!(started, 1, "a resolved approval must not dispatch twice");
    let finished: Vec<&Map<String, Value>> = events
        .iter()
        .filter(|event| {
            event["payload"]["type"] == "tool-finished" && event["payload"]["call"] == call
        })
        .collect();
    assert_eq!(finished.len(), 1, "{events:?}");
    assert_eq!(finished[0]["payload"]["outcome"]["status"], "Cancelled");

    // A finished run can still be addressed, and every decision reports
    // `finalized`; nothing is executed again.
    let finished_cancel = send_reply(
        &mut child,
        "finished-cancel",
        "cancel",
        json!({ "request": "req-finished-cancel", "run": run }),
    );
    assert_reply(&finished_cancel, "finalized");
    let finished_approve = send_reply(
        &mut child,
        "finished-approve",
        "approve",
        json!({
            "request": "req-finished-approve",
            "run": run,
            "call": call,
            "approval": approval,
        }),
    );
    assert_reply(&finished_approve, "finalized");
    let finished_deny = send_reply(
        &mut child,
        "finished-deny",
        "deny",
        json!({
            "request": "req-finished-deny",
            "run": run,
            "call": call,
            "approval": approval,
        }),
    );
    assert_reply(&finished_deny, "finalized");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        assert_ne!(
            frame.get("kind").and_then(Value::as_str),
            Some("event"),
            "a finalized target must not execute or emit again: {frame:?}"
        );
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn stdin_eof_while_a_tool_blocks_cancels_within_the_bound() {
    let mut child = StdioChild::spawn("eof-tool", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-eof-tool");
    let run = submit(&mut child, "submit-eof-tool", &session, "eof-block");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    let approved = approve_notice(&mut child, "approve-eof-tool", &notice);
    assert_eq!(approved, "accepted", "{notice:?}");
    let started = child.wait_for_event("tool-started", WAIT);
    let call = started["payload"]["call"]
        .as_str()
        .expect("tool call")
        .to_owned();

    let began = Instant::now();
    child.close_stdin();
    let bound = Duration::from_secs(7);
    let mut finished = Vec::new();
    let mut tool_succeeded = false;
    while let Some(frame) = child.next_frame_or_eof(bound.saturating_sub(began.elapsed())) {
        if frame.get("kind").and_then(Value::as_str) != Some("event") {
            continue;
        }
        if frame["payload"]["type"] == "run-finished" {
            finished.push(frame);
            continue;
        }
        if frame["payload"]["type"] == "tool-finished"
            && frame["payload"]["call"] == call
            && frame["payload"]["outcome"]["status"] == "Succeeded"
        {
            tool_succeeded = true;
        }
    }
    assert!(
        began.elapsed() < bound,
        "EOF reconciliation exceeded the 5 s bound plus margin"
    );
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    assert!(
        !tool_succeeded,
        "a blocked tool must never report success after EOF"
    );
    assert_eq!(
        finished.len(),
        1,
        "one terminal event expected: {finished:?}"
    );
    assert_eq!(finished[0]["payload"]["outcome"], "cancelled");
}

#[test]
fn invalid_utf8_from_the_client_is_an_invalid_frame() {
    let mut child = StdioChild::spawn("invalid-utf8", &["--scripted-provider"], &[]);
    child.handshake();
    child.send_raw(&[0xFF, 0xFE, b'\n']);
    let error = child.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "invalid-frame");
    assert_eq!(child.wait_exit(WAIT).code(), Some(3));
}

#[test]
fn too_many_pending_requests_reply_busy_once() {
    let marker = TempDir::new("hold-release");
    let marker_path = marker.path.join("release");
    let marker_arg = marker_path.to_str().expect("marker path");
    let mut child = StdioChild::spawn(
        "too-many",
        &["--scripted-provider"],
        &[("NXA_STDIO_TEST_HOLD_REQUESTS", marker_arg)],
    );
    child.handshake();
    let mut batch = Vec::new();
    for index in 1..=65 {
        let frame = request(
            &format!("hold-{index}"),
            "snapshot",
            json!({
                "request": format!("req-hold-{index}"),
                "run": "run-missing",
            }),
        );
        batch.extend_from_slice(
            serde_json::to_string(&frame)
                .expect("request encodes")
                .as_bytes(),
        );
        batch.push(b'\n');
    }
    child.send_raw(&batch);

    let busy = child.wait_for_frame(WAIT, |frame| {
        frame.get("kind").and_then(Value::as_str) == Some("reply")
            && frame.get("reply").and_then(Value::as_str) == Some("busy")
    });
    assert_eq!(busy["id"], "hold-65", "{busy:?}");
    assert_eq!(busy["error"]["code"], "too-many-requests", "{busy:?}");

    std::fs::write(&marker_path, b"release").expect("release marker");
    let mut answered = HashSet::new();
    while answered.len() < 64 {
        let reply = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("reply")
                && frame
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("hold-") && id != "hold-65")
        });
        let id = reply["id"].as_str().expect("reply id").to_owned();
        assert!(
            answered.insert(id.clone()),
            "request {id} received more than one reply"
        );
        assert_eq!(reply["reply"], "stale", "{reply:?}");
    }
    assert_eq!(answered.len(), 64);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn history_import_list_and_delete_over_stdio() {
    use nxa_core::store::StoredMessage;
    use nxa_core::{STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore};

    let history = TempDir::new("history-import");
    let legacy_session = SessionId::new("session-legacy").expect("legacy session id");
    let mut store = nxa_session::DirectorySessionStore::open_unified(&history.path)
        .unwrap()
        .for_project("default")
        .unwrap();
    let checkpoint = SessionCheckpoint::new(
        legacy_session.clone(),
        STORE_FORMAT_REVISION,
        1,
        vec![StoredMessage {
            source: "user".to_owned(),
            text: "legacy input".to_owned(),
            complete: true,
        }],
        "legacy-profile",
    )
    .expect("legacy checkpoint");
    store
        .save_checkpoint(&checkpoint)
        .expect("legacy checkpoint saves");
    // Release the fixture's writer lease before the child takes ownership.
    drop(store);
    let history_arg = history.path.to_str().expect("history path");
    let mut child = StdioChild::spawn(
        "history-import-stdio",
        &["--scripted-provider", "--history", history_arg],
        &[],
    );
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("history"))
    );

    let imported = send_reply(&mut child, "import-1", "history.import", json!({}));
    assert_eq!(imported["reply"], "rejected", "{imported:?}");
    assert_eq!(
        imported["error"]["category"], "unsupported-capability",
        "{imported:?}"
    );
    assert_eq!(imported["error"]["code"], "migration-required");

    fn list(child: &mut StdioChild, id: &str) -> Vec<String> {
        let reply = send_reply(
            child,
            id,
            "history.list",
            json!({ "request": format!("req-{id}"), "limit": 10 }),
        );
        assert_eq!(reply["reply"], "accepted", "{reply:?}");
        reply["result"]["sessions"]
            .as_array()
            .expect("session metadata page")
            .iter()
            .map(|metadata| metadata["session"].as_str().expect("session id").to_owned())
            .collect()
    }
    let listed = list(&mut child, "list-1");
    assert!(
        listed.contains(&legacy_session.as_str().to_owned()),
        "{listed:?}"
    );

    let deleted = send_reply(
        &mut child,
        "delete-1",
        "history.delete",
        json!({ "target": legacy_session.as_str() }),
    );
    assert_eq!(deleted["reply"], "accepted", "{deleted:?}");
    let listed = list(&mut child, "list-2");
    assert!(
        !listed.contains(&legacy_session.as_str().to_owned()),
        "{listed:?}"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    // Without `--history` the capability is absent and every history
    // operation is refused as unsupported.
    let mut child = StdioChild::spawn("history-absent", &["--scripted-provider"], &[]);
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert!(
        !ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("history"))
    );
    for (id, op, fields) in [
        (
            "absent-list",
            "history.list",
            json!({ "request": "req-absent-list", "limit": 10 }),
        ),
        ("absent-import", "history.import", json!({})),
        (
            "absent-delete",
            "history.delete",
            json!({ "target": "session-legacy" }),
        ),
        (
            "absent-restore",
            "history.restore",
            json!({ "target": "session-legacy" }),
        ),
    ] {
        let reply = send_reply(&mut child, id, op, fields);
        assert_eq!(reply["reply"], "rejected", "{reply:?}");
        assert_eq!(
            reply["error"]["category"], "unsupported-capability",
            "{reply:?}"
        );
        assert_eq!(reply["error"]["code"], "history-unavailable", "{reply:?}");
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

type ChatScript = Arc<dyn Fn(&Value) -> String + Send + Sync>;

struct MockChat {
    endpoint: String,
    requests: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl MockChat {
    fn spawn() -> Self {
        Self::start(None)
    }

    fn spawn_scripted(script: impl Fn(&Value) -> String + Send + Sync + 'static) -> Self {
        Self::start(Some(Arc::new(script)))
    }

    fn start(script: Option<ChatScript>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("mock listener binds");
        listener
            .set_nonblocking(true)
            .expect("mock listener is nonblocking");
        let endpoint = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let captured = Arc::clone(&requests);
        let stopped = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !stopped.load(Ordering::SeqCst) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // macOS/BSD accept inherits O_NONBLOCK from the
                        // listener; clear it so the read timeout below applies
                        // instead of an immediate WouldBlock.
                        stream
                            .set_nonblocking(false)
                            .expect("mock stream is blocking");
                        let request = read_chat_request(&mut stream);
                        let body = match &script {
                            Some(script) => script(&request),
                            None => text_sse("ok"),
                        };
                        captured.lock().expect("requests lockable").push(request);
                        write_chat_response(&mut stream, &body);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            endpoint,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    fn models(&self) -> Vec<String> {
        self.requests
            .lock()
            .expect("requests lockable")
            .iter()
            .filter_map(|request| request["model"].as_str().map(str::to_owned))
            .collect()
    }
}

impl Drop for MockChat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_chat_request(stream: &mut TcpStream) -> Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).expect("request head");
        head.push(byte[0]);
        assert!(head.len() < 16_384, "request head is bounded");
    }
    let head = String::from_utf8(head).expect("request head is UTF-8");
    assert!(
        head.starts_with("POST /v1/chat/completions HTTP/1.1"),
        "{head}"
    );
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .expect("content length")
        .parse::<usize>()
        .expect("content length parses");
    assert!(length < 2_000_000, "request body is bounded");
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).expect("request body");
    serde_json::from_slice(&body).expect("request body is JSON")
}

fn write_chat_response(stream: &mut TcpStream, body: &str) {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    for chunk in body.as_bytes().chunks(17) {
        let prefix = format!("{:x}\r\n", chunk.len());
        if stream.write_all(prefix.as_bytes()).is_err()
            || stream.write_all(chunk).is_err()
            || stream.write_all(b"\r\n").is_err()
        {
            return;
        }
    }
    let _ = stream.write_all(b"0\r\n\r\n");
    let _ = stream.flush();
}

fn text_sse(text: &str) -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({
            "choices": [{
                "index": 0,
                "delta": { "content": text },
                "finish_reason": "stop"
            }]
        })
    )
}

fn tool_call_sse(call: &str, name: &str, arguments: &Value) -> String {
    let open = json!({
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": call,
                    "type": "function",
                    "function": {"name": name, "arguments": arguments.to_string()}
                }]
            },
            "finish_reason": null
        }]
    });
    let finish = json!({
        "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]
    });
    format!("data: {open}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
}

fn write_two_model_config(directory: &TempDir, endpoint: &str, credential_env: &str) -> PathBuf {
    let path = directory.path.join("config.json");
    let document = json!({
        "revision": 2,
        "providers": [{
            "id": "mock",
            "display_name": "Mock",
            "adapter": "direct",
            "protocol": "chat_completions",
            "endpoint": endpoint,
            "credential": { "env": credential_env },
            "default_model": "a-model"
        }],
        "models": [
            { "id": "model-a", "provider": "mock", "name": "a-model" },
            { "id": "model-b", "provider": "mock", "name": "b-model" }
        ],
        "favourites": [],
        "recent": []
    });
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&document).expect("config encodes"),
    )
    .expect("config writes");
    path
}

fn spawn_live_child(
    label: &str,
    config: &std::path::Path,
    workspace: &std::path::Path,
    extra: &[&str],
) -> StdioChild {
    let mut args = vec![
        "--config",
        config.to_str().expect("config path"),
        "--tools-root",
        workspace.to_str().expect("workspace path"),
    ];
    args.extend_from_slice(extra);
    StdioChild::spawn(label, &args, &[("NXA_STDIO_TEST_KEY", "test-key")])
}

fn write_exploration_base(directory: &TempDir, allowed: &[&str]) -> PathBuf {
    let path = directory.path.join("base.json");
    let document = json!({
        "revision": 1,
        "defaults": {"server": {"exploration_models": allowed}}
    });
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&document).expect("base config encodes"),
    )
    .expect("base config writes");
    path
}

fn create_session_with_model(
    child: &mut StdioChild,
    id: &str,
    model: &str,
) -> (String, Map<String, Value>) {
    child.send_value(&request(id, "session.create", json!({ "model": model })));
    let reply = child.wait_for_reply(id, WAIT);
    let session = session_of(&reply);
    (session, reply)
}

fn submit_with_model(
    child: &mut StdioChild,
    id: &str,
    session: &str,
    model: Option<&str>,
) -> Map<String, Value> {
    let mut fields = json!({
        "session": session,
        "request": format!("req-{id}"),
        "input": "hello",
        "profile": "stdio-test",
    });
    if let Some(model) = model {
        fields["model"] = json!(model);
    }
    child.send_value(&request(id, "submit", fields));
    child.wait_for_reply(id, WAIT)
}

fn finish_run(child: &mut StdioChild, run: &str) {
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
                && frame.get("run").and_then(Value::as_str) == Some(run)
        });
        if event["payload"]["type"] == "run-finished" {
            assert_eq!(event["payload"]["outcome"], "completed", "{event:?}");
            return;
        }
    }
}

#[test]
fn submit_model_overrides_per_run_and_reaches_the_provider() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("model-workspace");
    let config_dir = TempDir::new("model-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "submit-model",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let (session, created) = create_session_with_model(&mut child, "create-model", "model-a");
    assert_eq!(created["result"]["model"], "model-a", "{created:?}");

    let first = submit_with_model(&mut child, "submit-a", &session, Some("model-a"));
    assert_eq!(first["reply"], "accepted", "{first:?}");
    assert_eq!(first["result"]["model"], "model-a", "{first:?}");
    let run = first["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    let second = submit_with_model(&mut child, "submit-b", &session, Some("model-b"));
    assert_eq!(second["reply"], "accepted", "{second:?}");
    assert_eq!(second["result"]["model"], "model-b", "{second:?}");
    let run = second["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    let default = submit_with_model(&mut child, "submit-default", &session, None);
    assert_eq!(default["reply"], "accepted", "{default:?}");
    assert_eq!(
        default["result"]["model"], "model-a",
        "a submit without model uses the session default"
    );
    let run = default["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    assert_eq!(
        mock.models(),
        vec![
            "a-model".to_owned(),
            "b-model".to_owned(),
            "a-model".to_owned()
        ],
        "each run reached the provider with its frozen model"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn onboarding_reloads_a_new_model_in_the_open_workspace_without_exposing_credentials() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("onboarding-workspace");
    let directory = TempDir::new("onboarding-config");
    let path = directory.path.join("config.json");
    let mut child = StdioChild::spawn(
        "onboarding",
        &[
            "--config",
            path.to_str().unwrap(),
            "--tools-root",
            workspace.path.to_str().unwrap(),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let session = create_session(&mut child, "initial");
    let missing = submit_with_model(&mut child, "missing", &session, None);
    assert_target_reply(&missing, "rejected", "no-model");
    write_two_model_config(&directory, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let reply = send_reply(&mut child, "refresh", "config.reload", json!({}));
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let text = Value::Object(reply).to_string();
    assert!(
        !text.contains("NXA_STDIO_TEST_KEY")
            && !text.contains("test-key")
            && !text.contains(&mock.endpoint)
    );
    assert!(mock.models().is_empty());
    let first = submit_with_model(&mut child, "first", &session, Some("model-b"));
    assert_eq!(first["reply"], "accepted", "{first:?}");
    finish_run(&mut child, first["result"]["run"].as_str().unwrap());
    assert_eq!(mock.models(), ["b-model"]);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn restored_workspace_session_accepts_an_explicit_live_model() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("restore-model-workspace");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let history = TempDir::new("restore-model-history");
    let profile = Arc::new(TempDir::new("restore-model-profile"));
    let config_dir = TempDir::new("restore-model-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let args = vec![
        "--config",
        config.to_str().expect("config path"),
        "--tools-root",
        workspace.path.to_str().expect("workspace path"),
        "--history",
        history.path.to_str().expect("history path"),
    ];
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let args = vec![
        "--config",
        config.to_str().expect("config path"),
        "--tools-root",
        workspace.path.to_str().expect("workspace path"),
        "--strict-tools",
        "--history-default",
    ];
    let env = [("NXA_STDIO_TEST_KEY", "test-key")];
    let mut child = StdioChild::spawn_in(&profile, &args, &env);
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-model", "model-a");
    let original = "remember this exact historical message";
    let first_run = submit(&mut child, "submit-original", &session, original);
    finish_run(&mut child, &first_run);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    let mut child = StdioChild::spawn_in(&profile, &args, &env);
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["protocol"], 1);
    let capacity = ready["limits"]["max_sessions"]
        .as_u64()
        .expect("max_sessions") as usize;
    for index in 0..=capacity {
        let failed = send_reply(
            &mut child,
            &format!("missing-{index}"),
            "history.restore",
            json!({ "target": format!("sess-missing-{index}") }),
        );
        assert_target_reply(&failed, "stale", "unknown-target");
    }
    let (fresh, created) =
        create_session_with_model(&mut child, "create-after-failed-restores", "model-a");
    assert_eq!(created["result"]["model"], "model-a", "{created:?}");
    assert_ne!(fresh, session);
    let restored = send_reply(
        &mut child,
        "restore",
        "history.restore",
        json!({
            "target": session,
            "helpers": true,
            "writable": true,
            "writable_helpers": true,
            "allow_helper_edits": true,
            "edit": true,
            "delivery": "steer"
        }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    assert_eq!(
        mock.models(),
        ["a-model"],
        "restore never calls the provider"
    );
    assert!(
        child
            .next_frame_or_eof(Duration::from_millis(100))
            .is_none(),
        "restore starts no run and grants no default model"
    );

    let missing = submit_with_model(&mut child, "missing-model", &session, None);
    assert_target_reply(&missing, "rejected", "no-model");
    let follow_up = submit_with_model(&mut child, "follow-up", &session, Some("model-b"));
    assert_eq!(follow_up["reply"], "accepted", "{follow_up:?}");
    assert_eq!(follow_up["result"]["model"], "model-b");
    let run = follow_up["result"]["run"].as_str().expect("run");
    assert_ne!(run, first_run);
    finish_run(&mut child, run);
    assert_eq!(mock.models(), ["a-model", "b-model"]);
    let captured = mock.requests.lock().expect("requests lockable");
    let tools = captured[1]["tools"].as_array().expect("restored tools");
    assert!(
        tools.iter().all(|tool| {
            !tool["function"]["name"]
                .as_str()
                .unwrap_or_default()
                .starts_with("delegate_")
        }),
        "restore must not install Helper tools implicitly: {tools:?}"
    );
    let messages = captured[1]["messages"].as_array().expect("messages");
    assert!(
        messages
            .iter()
            .any(|message| { message["role"] == "user" && message["content"] == original }),
        "restored user text was missing from the follow-up: {messages:?}"
    );
    drop(captured);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn model_less_restore_limits_the_frame_but_keeps_history_for_large_window_submit() {
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };

    let mock = MockChat::spawn();
    let workspace = TempDir::new("large-restore-workspace");
    let history = TempDir::new("large-restore-history");
    let config_dir = TempDir::new("large-restore-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut document: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    document["models"][1]["context_window_tokens"] = json!(2_000_000);
    std::fs::write(&config, document.to_string()).unwrap();

    let session = SessionId::new("sess-large-restore").unwrap();
    let mut store = nxa_session::DirectorySessionStore::open_unified(&history.path)
        .unwrap()
        .for_project("default")
        .unwrap();
    let checkpoint = SessionCheckpoint::new(
        session.clone(),
        STORE_FORMAT_REVISION,
        0,
        Vec::new(),
        "stdio-test",
    )
    .unwrap();
    store.initialize_session(&checkpoint).unwrap();
    // Each exchange is 60 KB in memory but over 70 KB on the wire after
    // escaping. Only 14 of 20 fit, even though 17 would fit by raw text size.
    let mut items = Vec::new();
    for index in 0..20 {
        items.push(ModelContextItem::user_text(format!("exchange-{index}")).unwrap());
        items.push(
            ModelContextItem::assistant_text(format!("answer-{index}"), "abcde\"".repeat(10_000))
                .unwrap(),
        );
    }
    store
        .append_source_items(&session, &RunId::new("run-saved").unwrap(), &items)
        .unwrap();
    drop(store);

    let mut child = StdioChild::spawn(
        "large-restore",
        &[
            "--config",
            config.to_str().unwrap(),
            "--tools-root",
            workspace.path.to_str().unwrap(),
            "--history",
            history.path.to_str().unwrap(),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let restored = send_reply(
        &mut child,
        "restore",
        "history.restore",
        json!({ "target": session.as_str() }),
    );
    assert_eq!(restored["reply"], "accepted");
    assert!(child.last_raw_frame().len() <= nxa_wire::MAX_FRAME_BYTES);
    let display = nxa_wire::decode_command_response(&restored["result"]["restored"]).unwrap();
    assert_eq!(display.restored_omitted_items(), 12);
    assert_eq!(display.restored_history(), &items[12..]);
    assert!(mock.models().is_empty());

    let follow_up = submit_with_model(&mut child, "follow-up", session.as_str(), Some("model-b"));
    assert_eq!(follow_up["reply"], "accepted", "{follow_up:?}");
    finish_run(&mut child, follow_up["result"]["run"].as_str().unwrap());
    assert_eq!(mock.models(), ["b-model"]);
    let captured = mock.requests.lock().unwrap();
    let messages = captured[0]["messages"].as_array().unwrap();
    assert!(
        messages
            .iter()
            .any(|message| message["content"] == "exchange-0")
    );
    drop(captured);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn workspace_rules_reach_the_provider_without_history_or_helpers() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("rules-workspace");
    let project = TempDir::new("rules-project");
    std::fs::write(workspace.path.join("AGENTS.md"), "default-workspace-rule").unwrap();
    let config_dir = TempDir::new("rules-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "rules",
        &[
            "--config",
            config.to_str().unwrap(),
            "--tools-root",
            workspace.path.to_str().unwrap(),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    for (index, params) in [
        json!({"model": "model-a"}),
        json!({"model": "model-a", "project_root": project.path}),
    ]
    .into_iter()
    .enumerate()
    {
        let created = send_reply(
            &mut child,
            &format!("create-{index}"),
            "session.create",
            params,
        );
        let reply = submit_with_model(
            &mut child,
            &format!("run-{index}"),
            &session_of(&created),
            None,
        );
        finish_run(&mut child, reply["result"]["run"].as_str().unwrap());
    }
    let requests = mock.requests.lock().unwrap();
    assert!(
        requests[0]["messages"]
            .to_string()
            .contains("default-workspace-rule")
    );
    assert!(
        !requests[1]["messages"]
            .to_string()
            .contains("default-workspace-rule")
    );
    drop(requests);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn wire_project_root_cannot_retarget_a_history_workspace() {
    let workspace = TempDir::new("history-root-workspace");
    let other = TempDir::new("history-root-other");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let history = TempDir::new("history-root-store");
    let workspace_root = workspace
        .path
        .canonicalize()
        .expect("canonical workspace root");
    let other_root = other.path.canonicalize().expect("canonical other root");
    let workspace_arg = workspace_root.to_str().expect("workspace path");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let args = vec![
        "--scripted-provider",
        "--history",
        history.path.to_str().expect("history path"),
        "--tools-root",
        workspace_arg,
    ];
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let args = vec![
        "--scripted-provider",
        "--history-default",
        "--strict-tools",
        "--tools-root",
        workspace_arg,
    ];
    let mut child = StdioChild::spawn("history-root", &args, &[]);
    child.handshake();
    let rejected = send_reply(
        &mut child,
        "create-other",
        "session.create",
        json!({"project_root": other_root.to_str().expect("other path")}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "invalid-input",
        "{rejected:?}"
    );
    assert_eq!(
        rejected["error"]["code"], "session-create-failed",
        "{rejected:?}"
    );
    assert!(rejected.get("result").is_none(), "{rejected:?}");

    let listed = send_reply(
        &mut child,
        "list-after-reject",
        "history.list",
        json!({"request": "req-after-reject", "limit": 10}),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    assert_eq!(listed["result"]["sessions"], json!([]));

    let created = send_reply(
        &mut child,
        "create-same",
        "session.create",
        json!({"project_root": workspace_root.to_str().expect("workspace path")}),
    );
    assert_eq!(created["reply"], "accepted", "{created:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn helpers_run_read_only_over_stdio_with_explicit_collection() {
    let mock = MockChat::spawn_scripted(helper_script);
    let workspace = TempDir::new("helpers-workspace");
    std::fs::write(workspace.path.join("notes.txt"), "project evidence")
        .expect("workspace file writes");
    let config_dir = TempDir::new("helpers-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let base = write_exploration_base(&config_dir, &["model-b"]);
    let mut child = StdioChild::spawn(
        "helpers",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--base-config",
            base.to_str().expect("base config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    child.send_value(&request(
        "create-helpers",
        "session.create",
        json!({
            "model": "model-a",
            "helpers": true,
            "writable": true,
            "writable_helpers": true,
            "allow_helper_edits": true,
            "edit": true,
            "delivery": "steer"
        }),
    ));
    let created = child.wait_for_reply("create-helpers", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], true, "{created:?}");
    assert_eq!(created["result"]["writable"], true, "{created:?}");

    let reply = submit_with_model(&mut child, "submit-helpers", &session, None);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let run = reply["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    let requests = mock.requests.lock().expect("requests lockable").clone();
    assert!(
        requests.iter().any(|request| request["model"] == "b-model"),
        "the Helper reached the provider with the allowed exploration model"
    );
    let parent = requests
        .iter()
        .rfind(|request| request["model"] == "a-model")
        .expect("parent provider request");
    let delegate_start = parent["tools"]
        .as_array()
        .expect("tool definitions")
        .iter()
        .find(|tool| tool["function"]["name"] == "delegate_start")
        .expect("delegate_start tool");
    let properties = delegate_start["function"]["parameters"]["properties"]
        .as_object()
        .expect("delegate_start properties");
    assert!(
        !properties.contains_key("files") && !properties.contains_key("delivery"),
        "helper registration must not expose Edit or automatic delivery: {properties:?}"
    );
    let parent_messages = parent["messages"].as_array().expect("parent messages");
    let collected = parent_messages
        .iter()
        .rfind(|message| message["role"] == "tool")
        .and_then(|message| message["content"].as_str())
        .expect("parent collected tool result");
    assert!(
        collected.contains("helper read-only evidence"),
        "parent receives the collected Helper result: {collected}"
    );
    let helper_request = requests
        .iter()
        .find(|request| {
            request["model"] == "b-model"
                && request["messages"].as_array().is_some_and(|messages| {
                    messages.iter().any(|message| message["role"] == "tool")
                })
        })
        .expect("Helper request after its mutation attempt");
    let helper_result = helper_request["messages"]
        .as_array()
        .expect("helper messages")
        .iter()
        .rfind(|message| message["role"] == "tool")
        .and_then(|message| message["content"].as_str())
        .expect("helper tool result");
    assert!(
        helper_result.contains("unknown tool"),
        "a Helper cannot run a mutation tool: {helper_result}"
    );
    assert!(
        !workspace.path.join("mutated.txt").exists(),
        "the mutation tool had no effect"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn late_model_resolves_explicit_helpers_after_create_without_a_model() {
    let mock = MockChat::spawn_scripted(helper_script);
    let workspace = TempDir::new("late-helpers-workspace");
    std::fs::write(workspace.path.join("notes.txt"), "project evidence")
        .expect("workspace file writes");
    let config_dir = TempDir::new("late-helpers-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let base = write_exploration_base(&config_dir, &["model-b"]);
    let mut child = StdioChild::spawn(
        "late-helpers",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--base-config",
            base.to_str().expect("base config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    child.send_value(&request(
        "create-late",
        "session.create",
        json!({"helpers": true}),
    ));
    let created = child.wait_for_reply("create-late", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], true, "{created:?}");
    assert!(created["result"]["model"].is_null(), "{created:?}");
    assert!(mock.requests.lock().expect("requests lockable").is_empty());
    let reply = submit_with_model(&mut child, "submit-late", &session, Some("model-a"));
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(reply["result"]["model"], "model-a", "{reply:?}");
    finish_run(&mut child, reply["result"]["run"].as_str().expect("run"));
    let requests = mock.requests.lock().expect("requests lockable").clone();
    assert!(
        requests.iter().any(|request| request["model"] == "b-model"),
        "late model selection must let explicit Helpers resolve their child: {requests:?}"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn session_without_helpers_has_no_delegate_tools_and_reports_false() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("no-helpers-workspace");
    let config_dir = TempDir::new("no-helpers-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "no-helpers",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    child.send_value(&request(
        "create-no-helpers",
        "session.create",
        json!({"model": "model-a", "helpers": false}),
    ));
    let created = child.wait_for_reply("create-no-helpers", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], false, "{created:?}");
    let reply = submit_with_model(&mut child, "submit-no-helpers", &session, None);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let run = reply["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);
    let requests = mock.requests.lock().expect("requests lockable").clone();
    let first = requests.first().expect("provider request");
    let names: Vec<&str> = first["tools"]
        .as_array()
        .expect("tool definitions")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert!(
        !names.iter().any(|name| name.starts_with("delegate_")),
        "helpers:false registers no delegation tools: {names:?}"
    );
    child.send_value(&request(
        "legacy-create",
        "session.create",
        json!({"model": "model-a"}),
    ));
    let legacy = child.wait_for_reply("legacy-create", WAIT);
    assert_eq!(legacy["result"]["helpers"], false, "{legacy:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    // Without a tools root there is no local project to explore, even when
    // the client asks for Helpers and scripted tools make creation possible.
    let bare_config_dir = TempDir::new("no-root-config");
    let bare_config =
        write_two_model_config(&bare_config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut bare = StdioChild::spawn(
        "no-helpers-root",
        &[
            "--config",
            bare_config.to_str().expect("config path"),
            "--scripted-provider",
        ],
        &[],
    );
    bare.handshake();
    bare.send_value(&request(
        "create-no-root",
        "session.create",
        json!({"model": "model-a", "helpers": true}),
    ));
    let created = bare.wait_for_reply("create-no-root", WAIT);
    session_of(&created);
    assert_eq!(created["result"]["helpers"], false, "{created:?}");
    bare.close_stdin();
    assert_eq!(bare.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn late_child_result_never_wakes_a_subsequent_turn() {
    fn wait_gate(gate: &(Mutex<bool>, std::sync::Condvar)) {
        let (lock, ready) = gate;
        let mut open = lock.lock().expect("gate lockable");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !*open && Instant::now() < deadline {
            let (guard, _) = ready
                .wait_timeout(open, deadline.saturating_duration_since(Instant::now()))
                .expect("gate wait");
            open = guard;
        }
        assert!(*open, "provider barrier timed out");
    }

    fn open_gate(gate: &(Mutex<bool>, std::sync::Condvar)) {
        let (lock, ready) = gate;
        *lock.lock().expect("gate lockable") = true;
        ready.notify_all();
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("provider binds");
    listener
        .set_nonblocking(true)
        .expect("provider is nonblocking");
    let endpoint = format!(
        "http://{}/v1",
        listener.local_addr().expect("provider address")
    );
    let requests = Arc::new(Mutex::new(Vec::new()));
    let child_gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let second_gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (child_started_tx, child_started_rx) = mpsc::channel();
    let (child_done_tx, child_done_rx) = mpsc::channel();
    let (second_started_tx, second_started_rx) = mpsc::channel();
    let worker_child = Arc::clone(&child_gate);
    let worker_second = Arc::clone(&second_gate);
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let recorded = Arc::clone(&requests);
    let worker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !worker_stop.load(Ordering::SeqCst) && Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_nonblocking(false)
                        .expect("provider stream blocks");
                    let recorded = Arc::clone(&recorded);
                    let child_gate = Arc::clone(&worker_child);
                    let second_gate = Arc::clone(&worker_second);
                    let child_started = child_started_tx.clone();
                    let child_done = child_done_tx.clone();
                    let second_started = second_started_tx.clone();
                    thread::spawn(move || {
                        let request = read_chat_request(&mut stream);
                        let model = request["model"].as_str().unwrap_or_default().to_owned();
                        let messages = request["messages"].as_array().cloned().unwrap_or_default();
                        let last_user = messages
                            .iter()
                            .rev()
                            .find(|message| message["role"] == "user")
                            .and_then(|message| message["content"].as_str())
                            .unwrap_or_default()
                            .to_owned();
                        recorded.lock().expect("requests lockable").push(request);
                        let body = if model == "b-model" {
                            let _ = child_started.send(());
                            wait_gate(&child_gate);
                            let body = text_sse("late child evidence");
                            write_chat_response(&mut stream, &body);
                            let _ = child_done.send(());
                            return;
                        } else if last_user == "second turn" {
                            let _ = second_started.send(());
                            wait_gate(&second_gate);
                            text_sse("second turn complete")
                        } else if messages.iter().any(|message| message["role"] == "tool") {
                            text_sse("parent finished without await")
                        } else {
                            tool_call_sse(
                                "late-start",
                                "delegate_start",
                                &json!({"role":"explore","task":"late child","model":"model-b"}),
                            )
                        };
                        write_chat_response(&mut stream, &body);
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let workspace = TempDir::new("late-child-workspace");
    std::fs::write(workspace.path.join("notes.txt"), "project evidence")
        .expect("workspace file writes");
    let config_dir = TempDir::new("late-child-config");
    let config = write_two_model_config(&config_dir, &endpoint, "NXA_STDIO_TEST_KEY");
    let base = write_exploration_base(&config_dir, &["model-b"]);
    let mut child = StdioChild::spawn(
        "late-child",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--base-config",
            base.to_str().expect("base config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    child.send_value(&request(
        "create-late-child",
        "session.create",
        json!({"model": "model-a", "helpers": true}),
    ));
    let created = child.wait_for_reply("create-late-child", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], true, "{created:?}");
    let first = submit(
        &mut child,
        "submit-first-child",
        &session,
        "start late child",
    );
    let first_events = collect_run_events(&mut child, &first);
    assert_eq!(
        first_events.last().expect("first terminal")["payload"]["outcome"],
        "completed"
    );
    assert!(first_events.iter().all(|event| {
        !matches!(
            event["payload"]["type"].as_str(),
            Some("child-completion" | "user-steered")
        )
    }));
    child_started_rx
        .recv_timeout(WAIT)
        .expect("child provider reached");

    let second = submit(&mut child, "submit-second-turn", &session, "second turn");
    second_started_rx
        .recv_timeout(WAIT)
        .expect("second turn provider reached");
    open_gate(&child_gate);
    child_done_rx
        .recv_timeout(WAIT)
        .expect("child provider replied");
    open_gate(&second_gate);
    let second_events = collect_run_events(&mut child, &second);
    assert_eq!(
        second_events.last().expect("second terminal")["payload"]["outcome"],
        "completed"
    );
    assert!(
        second_events.iter().all(|event| {
            !matches!(
                event["payload"]["type"].as_str(),
                Some("child-completion" | "user-steered")
            )
        }),
        "{second_events:?}"
    );
    let captured = requests.lock().expect("requests lockable").clone();
    assert_eq!(
        captured
            .iter()
            .filter(|request| request["model"] == "b-model")
            .count(),
        1
    );
    let second_request = captured
        .iter()
        .find(|request| {
            request["model"] == "a-model"
                && request["messages"].as_array().is_some_and(|messages| {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "user")
                        .and_then(|message| message["content"].as_str())
                        == Some("second turn")
                })
        })
        .expect("second turn provider request");
    assert!(
        !second_request["messages"]
            .to_string()
            .contains("late child evidence"),
        "late child output entered the subsequent turn: {second_request}"
    );
    assert!(
        child
            .next_frame_or_eof(Duration::from_millis(300))
            .is_none(),
        "late child output produced an unsolicited event or run"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    stop.store(true, Ordering::SeqCst);
    worker.join().expect("provider worker joins");
}

fn helper_script(request: &Value) -> String {
    let model = request["model"].as_str().unwrap_or_default();
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    if model == "b-model" {
        if messages.iter().any(|message| message["role"] == "tool") {
            return text_sse("helper read-only evidence");
        }
        return tool_call_sse(
            "helper-write",
            "host_write",
            &json!({"path": "mutated.txt", "content": "not allowed"}),
        );
    }
    let tool_results: Vec<&Value> = messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .collect();
    if tool_results.is_empty() {
        return tool_call_sse(
            "parent-start",
            "delegate_start",
            &json!({"role": "explore", "task": "inspect the project", "model": "model-b"}),
        );
    }
    if tool_results.len() == 1 {
        let job = tool_results[0]["content"]
            .as_str()
            .and_then(|content| serde_json::from_str::<Value>(content).ok())
            .and_then(|result| result["job_id"].as_str().map(str::to_owned))
            .expect("delegate_start result carries a job id");
        return tool_call_sse("parent-await", "delegate_await", &json!({"job_id": job}));
    }
    text_sse("parent collected result")
}

#[test]
fn unknown_submit_model_is_rejected_without_a_run_or_request() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("unknown-model-workspace");
    let config_dir = TempDir::new("unknown-model-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "unknown-model",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-unknown", "model-a");
    let reply = submit_with_model(
        &mut child,
        "submit-unknown",
        &session,
        Some("model-missing"),
    );
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "invalid-input", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "selected model is unknown",
        "{reply:?}"
    );
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        panic!("a rejected model must not start a run: {frame:?}");
    }
    thread::sleep(Duration::from_millis(100));
    assert!(
        mock.models().is_empty(),
        "a rejected model must not reach the provider"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn missing_submit_credential_is_authentication_and_starts_no_run() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("missing-credential-workspace");
    let config_dir = TempDir::new("missing-credential-config");
    let config = write_two_model_config(
        &config_dir,
        &mock.endpoint,
        "NXA_STDIO_TEST_MISSING_KEY_9F2C",
    );
    let mut child = StdioChild::spawn(
        "missing-credential",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[],
    );
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-missing", "model-a");
    let reply = submit_with_model(&mut child, "submit-missing", &session, None);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "authentication", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "provider credential is unavailable",
        "{reply:?}"
    );
    assert_eq!(reply["error"]["retry"], "safe-to-retry", "{reply:?}");
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        panic!("a missing credential must not start a run: {frame:?}");
    }
    thread::sleep(Duration::from_millis(100));
    assert!(
        mock.models().is_empty(),
        "a missing credential must not reach the provider"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn disabled_provider_submit_is_rejected_without_run_or_request() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("disabled-provider-workspace");
    let config_dir = TempDir::new("disabled-provider-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut document: Value =
        serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    document["providers"][0]["enabled"] = json!(false);
    std::fs::write(&config, document.to_string()).unwrap();
    let mut child = spawn_live_child("disabled-provider", &config, &workspace.path, &[]);
    child.handshake();
    let session = create_session(&mut child, "create-disabled");
    let reply = submit_with_model(&mut child, "submit-disabled", &session, Some("model-a"));
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "invalid-input", "{reply:?}");
    assert_eq!(reply["error"]["code"], "model-unavailable", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "selected provider is disabled",
        "{reply:?}"
    );
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(250)) {
        panic!("disabled provider started a frame: {frame:?}");
    }
    assert!(
        mock.models().is_empty(),
        "disabled provider must not be called"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn strict_policy_denies_write_and_rejects_model_switch_during_approval() {
    let mock = MockChat::spawn_scripted(|request| {
        let has_result = request["messages"]
            .as_array()
            .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
        if has_result {
            text_sse("done")
        } else {
            tool_call_sse(
                "write",
                "host_write",
                &json!({"path": "out.txt", "content": "changed"}),
            )
        }
    });
    let workspace = TempDir::new("strict-plan-workspace");
    std::fs::write(workspace.path.join("out.txt"), "before").expect("fixture file");
    let config_dir = TempDir::new("strict-plan-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut strict = spawn_live_child(
        "strict-policy",
        &config,
        &workspace.path,
        &["--strict-tools"],
    );
    strict.handshake();
    let (session, _) = create_session_with_model(&mut strict, "create-strict", "model-a");
    let run = submit(&mut strict, "submit-strict", &session, "write");
    let notice = strict.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);

    let busy = submit_with_model(&mut strict, "submit-switch-busy", &session, Some("model-b"));
    assert_eq!(busy["reply"], "busy", "{busy:?}");
    assert!(busy.get("result").is_none(), "{busy:?}");
    assert_eq!(
        mock.requests.lock().expect("requests lockable").len(),
        1,
        "a busy submission must not start inference"
    );

    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();
    strict.send_value(&request(
        "deny-strict",
        "deny",
        json!({
            "request": "req-deny-strict",
            "run": notice["run"],
            "call": call,
            "approval": approval,
        }),
    ));
    assert_eq!(
        strict.wait_for_reply("deny-strict", WAIT)["reply"],
        "accepted"
    );
    let events = collect_run_events(&mut strict, &run);
    let denied = |events: &[Map<String, Value>]| {
        events.iter().any(|event| {
            event["payload"]["type"] == "tool-finished"
                && event["payload"]["outcome"]["status"] == "Denied"
                && event["payload"]["outcome"]["effect"] == "NotStarted"
        })
    };
    assert!(denied(&events), "{events:?}");
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("out.txt")).expect("fixture file"),
        "before"
    );
    strict.close_stdin();
    assert_eq!(strict.wait_exit(WAIT).code(), Some(0));
}

#[cfg(unix)]
#[test]
fn submit_skill_is_scoped_to_user_catalog_and_its_run() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("skill-scope-workspace");
    let config_dir = TempDir::new("skill-scope-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    for (root, marker) in [
        (config_dir.path.join("skills/review"), "USER_SKILL_MARKER"),
        (
            workspace.path.join(".agents/skills/review"),
            "PROJECT_SKILL_MARKER",
        ),
    ] {
        std::fs::create_dir_all(&root).expect("skill directory");
        std::fs::write(
            root.join("SKILL.md"),
            format!("---\nname: review\ndescription: Review changes\n---\n{marker}"),
        )
        .expect("skill body");
    }
    let mut child = spawn_live_child("skill-scope", &config, &workspace.path, &[]);
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-skill", "model-a");
    let rejected = send_reply(
        &mut child,
        "submit-project-skill",
        "submit",
        json!({
            "session": session,
            "request": "req-project-skill",
            "input": "no",
            "profile": "stdio-test",
            "skill": "project:review",
        }),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["code"], "skill-unavailable",
        "{rejected:?}"
    );
    assert!(mock.models().is_empty());
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(200)) {
        panic!("rejected project skill started a frame: {frame:?}");
    }
    let accepted = send_reply(
        &mut child,
        "submit-user-skill",
        "submit",
        json!({
            "session": session,
            "request": "req-user-skill",
            "input": "use skill",
            "profile": "stdio-test",
            "skill": "user:review",
        }),
    );
    assert_eq!(accepted["reply"], "accepted", "{accepted:?}");
    let run = accepted["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);
    let follow_up = submit(&mut child, "submit-no-skill", &session, "follow up");
    finish_run(&mut child, &follow_up);
    let requests = mock.requests.lock().expect("requests lockable").clone();
    assert_eq!(requests.len(), 2);
    let first = requests[0].to_string();
    assert!(
        first.contains("USER_SKILL_MARKER") && !first.contains("PROJECT_SKILL_MARKER"),
        "selected user skill must reach only its run: {first}"
    );
    assert!(
        !requests[1].to_string().contains("USER_SKILL_MARKER"),
        "skill body must not leak into a later run"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

const ALPHA_ENDPOINT: &str = "https://alpha-endpoint.invalid/v1";
const BETA_ENDPOINT: &str = "https://beta-endpoint.invalid/v1";
const ALPHA_STORED_REFERENCE: &str = "alpha_stored_reference";
const BETA_ENV_REFERENCE: &str = "BETA_SECRET_REFERENCE_9F2C";

fn write_secret_config(directory: &TempDir) -> PathBuf {
    let path = directory.path.join("config.json");
    let document = json!({
        "revision": 2,
        "providers": [
            {
                "id": "alpha",
                "display_name": "Alpha",
                "adapter": "direct",
                "protocol": "chat_completions",
                "endpoint": ALPHA_ENDPOINT,
                "credential": { "stored": ALPHA_STORED_REFERENCE },
                "default_model": "alpha-model"
            },
            {
                "id": "beta",
                "display_name": "Beta",
                "adapter": "direct",
                "protocol": "chat_completions",
                "endpoint": BETA_ENDPOINT,
                "credential": { "env": BETA_ENV_REFERENCE },
                "default_model": "beta-model"
            }
        ],
        "models": [
            { "id": "alpha-model-id", "provider": "alpha", "name": "alpha-model" },
            { "id": "beta-model-id", "provider": "beta", "name": "beta-model" }
        ],
        "favourites": ["alpha-model-id"],
        "recent": ["beta-model-id"]
    });
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&document).expect("config encodes"),
    )
    .expect("config writes");
    path
}

fn read_config(path: &PathBuf) -> Value {
    serde_json::from_slice(&std::fs::read(path).expect("config reads"))
        .expect("config is valid JSON")
}

#[test]
fn config_get_returns_models_favourites_recents_without_secrets() {
    let directory = TempDir::new("config-get");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-get",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();
    child.send_value(&request("config-get-1", "config.get", json!({})));
    let reply = child.wait_for_reply("config-get-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let result = &reply["result"];
    assert_eq!(result["models"][0]["id"], "alpha-model-id", "{result:?}");
    assert_eq!(result["models"][1]["id"], "beta-model-id", "{result:?}");
    assert_eq!(result["favourites"][0], "alpha-model-id", "{result:?}");
    assert_eq!(result["recent"][0], "beta-model-id", "{result:?}");
    assert_eq!(result["providers"][0]["enabled"], true, "{result:?}");
    assert!(result["revision"].as_u64().is_some(), "{result:?}");

    let raw = child.last_raw_frame();
    // Report only which forbidden fixture matched, never its value or the
    // frame, so the assertion itself cannot echo a credential-shaped string.
    for (index, forbidden) in [
        ALPHA_ENDPOINT,
        BETA_ENDPOINT,
        ALPHA_STORED_REFERENCE,
        BETA_ENV_REFERENCE,
        "credential",
        "endpoint",
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            !raw.contains(forbidden),
            "config snapshot contains forbidden fixture #{index}"
        );
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn config_record_use_and_set_show_reasoning_persist_to_the_file() {
    let directory = TempDir::new("config-write");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-write",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();

    child.send_value(&request(
        "record-1",
        "config.record-use",
        json!({ "model": "alpha-model-id" }),
    ));
    let reply = child.wait_for_reply("record-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["recent"][0], "alpha-model-id",
        "the reply carries the updated snapshot"
    );
    assert!(reply["result"]["revision"].as_u64().unwrap_or(0) >= 1);
    let persisted = read_config(&path);
    assert_eq!(
        persisted["recent"][0], "alpha-model-id",
        "record-use updates the file on disk"
    );

    child.send_value(&request(
        "show-1",
        "config.set-show-reasoning",
        json!({ "show": true }),
    ));
    let reply = child.wait_for_reply("show-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(reply["result"]["show_reasoning"], true, "{reply:?}");
    let persisted = read_config(&path);
    assert_eq!(
        persisted["show_reasoning"], true,
        "set-show-reasoning persists"
    );

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn config_record_use_survives_a_concurrent_external_edit() {
    let directory = TempDir::new("config-d4");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-d4",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();

    child.send_value(&request(
        "record-before-edit",
        "config.record-use",
        json!({ "model": "alpha-model-id" }),
    ));
    assert_eq!(
        child.wait_for_reply("record-before-edit", WAIT)["reply"],
        "accepted"
    );

    let mut edited = read_config(&path);
    edited["providers"]
        .as_array_mut()
        .expect("providers")
        .push(json!({
            "id": "gamma",
            "display_name": "Gamma",
            "adapter": "direct",
            "protocol": "chat_completions",
            "endpoint": "https://gamma-endpoint.invalid/v1",
            "credential": { "env": "GAMMA_ENV_REFERENCE" },
            "default_model": "gamma-model"
        }));
    edited["models"]
        .as_array_mut()
        .expect("models")
        .push(json!({
            "id": "gamma-model-id",
            "provider": "gamma",
            "name": "gamma-model"
        }));
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&edited).expect("edited config encodes"),
    )
    .expect("external edit writes");

    child.send_value(&request(
        "record-after-edit",
        "config.record-use",
        json!({ "model": "beta-model-id" }),
    ));
    let reply = child.wait_for_reply("record-after-edit", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert!(
        reply["result"]["providers"]
            .as_array()
            .expect("providers")
            .iter()
            .any(|provider| provider["id"] == "gamma"),
        "the D4 re-read keeps the concurrent provider: {reply:?}"
    );

    let persisted = read_config(&path);
    assert!(
        persisted["providers"]
            .as_array()
            .expect("providers")
            .iter()
            .any(|provider| provider["id"] == "gamma"),
        "the concurrent external edit survives the next record-use"
    );
    assert!(
        persisted["models"]
            .as_array()
            .expect("models")
            .iter()
            .any(|model| model["id"] == "gamma-model-id"),
        "the concurrent external model survives"
    );
    assert_eq!(
        persisted["recent"][0], "beta-model-id",
        "the later record-use is still persisted"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(unix)]
#[test]
fn unwritable_config_path_rejects_but_keeps_the_in_memory_change() {
    use std::os::unix::fs::PermissionsExt;

    let directory = TempDir::new("config-unwritable");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-unwritable",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();
    std::fs::set_permissions(&directory.path, std::fs::Permissions::from_mode(0o500))
        .expect("directory becomes read-only");

    child.send_value(&request(
        "record-unwritable",
        "config.record-use",
        json!({ "model": "alpha-model-id" }),
    ));
    let reply = child.wait_for_reply("record-unwritable", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["code"], "config-save-failed", "{reply:?}");
    assert_eq!(
        reply["result"]["recent"][0], "alpha-model-id",
        "the rejected reply still carries the in-memory snapshot"
    );

    child.send_value(&request("get-after-failure", "config.get", json!({})));
    let reply = child.wait_for_reply("get-after-failure", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["recent"][0], "alpha-model-id",
        "the in-memory change is visible to the next config.get"
    );

    std::fs::set_permissions(&directory.path, std::fs::Permissions::from_mode(0o700))
        .expect("directory is writable again for cleanup");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(unix)]
fn write_user_skill(home: &std::path::Path, name: &str, description: &str, body: &str) {
    let directory = home.join("config/nxa/skills").join(name);
    std::fs::create_dir_all(&directory).expect("skill directory");
    std::fs::write(
        directory.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}"),
    )
    .expect("skill body");
}

#[cfg(unix)]
#[test]
fn skills_catalog_and_preview_match_the_in_process_reader() {
    use nxa_tools::skills::SkillCatalog;

    let mut child = StdioChild::spawn("skills-catalog", &["--scripted-provider"], &[]);
    let home = child._home.path.clone();
    write_user_skill(&home, "review", "Review changes", "Private preview");
    child.handshake();

    let config_path = home.join("config/nxa/config.json");
    let catalog = SkillCatalog::for_user_config(Some(&config_path));

    child.send_value(&request("skills-list", "skills.list", json!({})));
    let reply = child.wait_for_reply("skills-list", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let expected = catalog
        .entries()
        .expect("in-process catalog")
        .into_iter()
        .map(|entry| json!({ "id": entry.id, "description": entry.description }))
        .collect::<Vec<_>>();
    assert_eq!(reply["result"]["entries"], json!(expected), "{reply:?}");

    child.send_value(&request(
        "skills-preview",
        "skills.preview",
        json!({ "skill": "user:review" }),
    ));
    let reply = child.wait_for_reply("skills-preview", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let expected = catalog.preview("user:review").expect("in-process preview");
    assert_eq!(reply["result"]["title"], expected.title, "{reply:?}");
    assert_eq!(reply["result"]["text"], "Private preview", "{reply:?}");
    assert_eq!(reply["result"]["truncated"], false, "{reply:?}");

    child.send_value(&request(
        "skills-invalid",
        "skills.preview",
        json!({ "skill": "not-an-id" }),
    ));
    let reply = child.wait_for_reply("skills-invalid", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["code"], "invalid-skill", "{reply:?}");

    child.send_value(&request(
        "skills-unknown",
        "skills.preview",
        json!({ "skill": "user:missing" }),
    ));
    let reply = child.wait_for_reply("skills-unknown", WAIT);
    assert_eq!(reply["reply"], "stale", "{reply:?}");
    assert_eq!(reply["error"]["code"], "unknown-skill", "{reply:?}");

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[test]
fn project_complete_matches_the_shared_in_process_scan_and_jails() {
    let workspace = TempDir::new("project-complete-workspace");
    let outside = TempDir::new("project-complete-outside");
    std::fs::create_dir_all(workspace.path.join("src/nested")).expect("src tree");
    std::fs::write(workspace.path.join("src/main.rs"), "main").expect("main");
    std::fs::write(workspace.path.join("src/nested/deep.txt"), "deep").expect("deep");
    std::fs::write(workspace.path.join(".env"), "hidden").expect("hidden");
    std::fs::create_dir_all(workspace.path.join(".git")).expect("git dir");
    std::fs::write(workspace.path.join(".git/config"), "protected").expect("protected");
    std::fs::write(outside.path.join("secret.txt"), "secret").expect("outside");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside.path, workspace.path.join("escape"))
        .expect("outside symlink");

    let mut child = StdioChild::spawn(
        "project-complete",
        &[
            "--scripted-provider",
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[],
    );
    child.handshake();
    let root = workspace.path.canonicalize().expect("canonical workspace");

    for (id, prefix) in [
        ("complete-nested", "src/mai"),
        ("complete-hidden", ".env"),
        ("complete-excluded", ".git/"),
        ("complete-parent", "../x"),
        ("complete-absolute", "/etc"),
        ("complete-symlink", "escape/"),
    ] {
        child.send_value(&request(
            id,
            "project.complete",
            json!({ "prefix": prefix, "limit": 10 }),
        ));
        let reply = child.wait_for_reply(id, WAIT);
        assert_eq!(reply["reply"], "accepted", "{reply:?} for {prefix}");
        let expected = nxa_tools::project_complete::complete_project_paths(
            &root,
            prefix,
            nxa_tools::project_complete::MAX_RESULTS,
        );
        assert_eq!(
            reply["result"]["paths"],
            json!(expected.paths),
            "{prefix} differs from the shared scan"
        );
        assert_eq!(
            reply["result"]["truncated"], expected.truncated,
            "{prefix} truncation differs"
        );
        if matches!(prefix, "../x" | "/etc" | ".git/" | "escape/") {
            assert_eq!(reply["result"]["paths"], json!([]), "{prefix} escaped");
        }
    }

    for index in 0..4 {
        std::fs::write(workspace.path.join(format!("notes-{index}.txt")), "note").expect("note");
    }
    child.send_value(&request(
        "complete-limit",
        "project.complete",
        json!({ "prefix": "notes-", "limit": 2 }),
    ));
    let reply = child.wait_for_reply("complete-limit", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["paths"].as_array().map(Vec::len),
        Some(2),
        "{reply:?}"
    );
    assert_eq!(reply["result"]["truncated"], true, "{reply:?}");

    for index in 0..12 {
        std::fs::write(workspace.path.join(format!("cap-{index:02}.txt")), "cap")
            .expect("cap file");
    }
    child.send_value(&request(
        "complete-cap",
        "project.complete",
        json!({ "prefix": "cap-", "limit": 50 }),
    ));
    let reply = child.wait_for_reply("complete-cap", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["paths"].as_array().map(Vec::len),
        Some(nxa_tools::project_complete::MAX_RESULTS),
        "a limit above the maximum is capped: {reply:?}"
    );
    assert_eq!(reply["result"]["truncated"], true, "{reply:?}");

    for index in 0..1_050 {
        std::fs::write(workspace.path.join(format!("bulk-{index:04}.txt")), "bulk")
            .expect("bulk file");
    }
    child.send_value(&request(
        "complete-budget",
        "project.complete",
        json!({ "prefix": "bulk-", "limit": 10 }),
    ));
    let reply = child.wait_for_reply("complete-budget", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["truncated"], true,
        "the scan budget/entry bound reports truncation: {reply:?}"
    );
    assert!(
        reply["result"]["paths"]
            .as_array()
            .is_some_and(|paths| paths.len() <= nxa_tools::project_complete::MAX_RESULTS)
    );

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(not(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
)))]
#[test]
fn task_views_capability_and_requests_stay_unavailable_by_default() {
    let workspace = TempDir::new("task-views-off-workspace");
    let workspace_arg = workspace.path.to_str().expect("workspace path");
    let mut child = StdioChild::spawn(
        "task-views-off",
        &["--scripted-provider", "--tools-root", workspace_arg],
        &[],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    let capabilities = ready["capabilities"].as_array().expect("capabilities");
    assert!(
        !capabilities.contains(&json!("task-views-v1")),
        "default and unsupported builds never advertise task views: {capabilities:?}"
    );
    let rejected = send_reply(
        &mut child,
        "create-tasks-off",
        "session.create-tasks",
        json!({"model": "model-1"}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    assert!(rejected.get("result").is_none(), "{rejected:?}");

    child.send_value(&request("create-ordinary", "session.create", json!({})));
    let ordinary = child.wait_for_reply("create-ordinary", WAIT);
    assert_eq!(ordinary["reply"], "accepted", "{ordinary:?}");
    assert!(
        ordinary["result"].get("task_views").is_none(),
        "ordinary create keeps its old result shape: {ordinary:?}"
    );
    let session = session_of(&ordinary);
    let denied = send_reply(
        &mut child,
        "inspect-off",
        "task.inspect",
        json!({"session": session, "action": "list"}),
    );
    assert_eq!(denied["reply"], "rejected", "{denied:?}");
    assert_eq!(
        denied["error"]["category"], "unsupported-capability",
        "{denied:?}"
    );
    assert_eq!(denied["error"]["code"], "task-views-unavailable");
    let closed = send_reply(
        &mut child,
        "close-off",
        "session.close",
        json!({"session": session}),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[allow(dead_code)]
struct TaskChild {
    child: StdioChild,
    _mock: MockChat,
    _config: TempDir,
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn spawn_task_child(
    label: &str,
    workspace: &TempDir,
    envs: &[(&str, &str)],
    script: impl Fn(&Value) -> String + Send + Sync + 'static,
) -> TaskChild {
    let mock = MockChat::spawn_scripted(script);
    let config_dir = TempDir::new(&format!("{label}-config"));
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut environment = vec![("NXA_STDIO_TEST_KEY", "test-key")];
    environment.extend_from_slice(envs);
    let child = StdioChild::spawn(
        label,
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &environment,
    );
    TaskChild {
        child,
        _mock: mock,
        _config: config_dir,
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn create_task_session(child: &mut StdioChild, id: &str, model: &str) -> String {
    child.send_value(&request(
        id,
        "session.create-tasks",
        json!({ "model": model }),
    ));
    let reply = child.wait_for_reply(id, WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(reply["result"]["task_views"], true, "{reply:?}");
    assert_eq!(reply["result"]["writable"], true, "{reply:?}");
    assert_eq!(reply["result"]["model"], model, "{reply:?}");
    assert!(reply["result"].get("helpers").is_some(), "{reply:?}");
    session_of(&reply)
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn background_command_args(pid_file: &str) -> Value {
    json!({
        "background": true,
        "argv": [
            "/bin/sh",
            "-c",
            "exec 9>\"$1\"; echo $$ >&9; printf hello; exec /bin/sleep 30",
            "sh",
            pid_file,
        ],
    })
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn background_task_script(pid_file: String) -> impl Fn(&Value) -> String + Send + Sync + 'static {
    let args = background_command_args(&pid_file);
    move |request: &Value| {
        let last = request["messages"]
            .as_array()
            .and_then(|messages| messages.last())
            .cloned()
            .unwrap_or(Value::Null);
        if last["role"] == "tool" {
            text_sse("done")
        } else {
            tool_call_sse("call-task", "host_exec", &args)
        }
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn start_background_task(child: &mut StdioChild, id: &str, session: &str) -> String {
    let run = submit(child, id, session, "start-bg");
    let mut call: Option<String> = None;
    let mut receipt = None;
    loop {
        let frame = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
                && frame.get("run").and_then(Value::as_str) == Some(run.as_str())
        });
        let payload = &frame["payload"];
        assert_ne!(
            payload["type"], "approval-required",
            "background host_exec in an allowed development workspace must start without approval: {frame:?}"
        );
        match payload["type"].as_str() {
            Some("tool-started") if payload["tool"] == "host_exec" => {
                call = Some(
                    payload["call"]
                        .as_str()
                        .expect("tool call identity")
                        .to_owned(),
                );
            }
            Some("tool-finished")
                if call
                    .as_deref()
                    .is_some_and(|call_id| payload["call"] == call_id) =>
            {
                assert_eq!(payload["outcome"]["status"], "Succeeded", "{frame:?}");
                let content = payload["outcome"]["content"]
                    .as_str()
                    .expect("receipt content");
                receipt = Some(serde_json::from_str::<Value>(content).expect("receipt JSON"));
            }
            Some("run-finished") => {
                assert_eq!(payload["outcome"], "completed", "{frame:?}");
                break;
            }
            _ => {}
        }
    }
    let receipt = receipt.expect("start receipt was observed");
    assert_eq!(receipt["started"], true, "{receipt:?}");
    receipt["task_id"].as_str().expect("task id").to_owned()
}

// The Linux sandbox uses a PID namespace, so the shell's `$$` is not a host
// PID. Its inherited descriptor on the marker file remains visible as a host
// `/proc/*/fd` entry for as long as the command lives, even if the workspace
// directory is removed.
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
struct BackgroundProcess {
    #[cfg(target_os = "macos")]
    pid: String,
    #[cfg(target_os = "linux")]
    marker_dev_ino: (u64, u64),
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
impl BackgroundProcess {
    fn alive(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            Command::new("kill")
                .args(["-0", &self.pid])
                .status()
                .is_ok_and(|status| status.success())
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;

            std::fs::read_dir("/proc")
                .expect("host process directory")
                .flatten()
                .any(|entry| {
                    std::fs::metadata(entry.path().join("fd/9"))
                        .is_ok_and(|m| (m.dev(), m.ino()) == self.marker_dev_ino)
                })
        }
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn wait_background_process(path: &std::path::Path, timeout: Duration) -> BackgroundProcess {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(mut file) = std::fs::File::open(path) {
            let mut text = String::new();
            if file.read_to_string(&mut text).is_ok() {
                let pid = text.trim();
                if !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()) {
                    #[cfg(target_os = "macos")]
                    return BackgroundProcess {
                        pid: pid.to_owned(),
                    };
                    #[cfg(target_os = "linux")]
                    {
                        use std::os::unix::fs::MetadataExt;

                        let metadata = file.metadata().expect("marker file metadata");
                        return BackgroundProcess {
                            marker_dev_ino: (metadata.dev(), metadata.ino()),
                        };
                    }
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "background command did not write its pid"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn repeated_text_sse(chunks: usize, size: usize) -> String {
    let mut body = String::new();
    for _ in 0..chunks {
        let chunk = json!({
            "choices": [{
                "index": 0,
                "delta": { "content": "x".repeat(size) },
                "finish_reason": null
            }]
        });
        body.push_str("data: ");
        body.push_str(&chunk.to_string());
        body.push_str("\n\n");
    }
    let finish = json!({
        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
    });
    body.push_str(&format!("data: {finish}\n\n"));
    body.push_str("data: [DONE]\n\n");
    body
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_session_create_rejects_scripted_strict_and_workspace_less_modes() {
    let workspace = TempDir::new("task-reject-workspace");
    let workspace_arg = workspace.path.to_str().expect("workspace path");

    let mut scripted = StdioChild::spawn(
        "task-reject-scripted",
        &["--scripted-provider", "--tools-root", workspace_arg],
        &[],
    );
    scripted.send_value(&hello(1, 1));
    let ready = scripted.wait_for_kind("ready", WAIT);
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("task-views-v1"))
    );
    let rejected = send_reply(
        &mut scripted,
        "create-scripted-tasks",
        "session.create-tasks",
        json!({"model": "model-1", "helpers": true}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    assert!(rejected.get("result").is_none(), "{rejected:?}");
    let ordinary = create_session(&mut scripted, "create-scripted-ordinary");
    let denied = send_reply(
        &mut scripted,
        "inspect-scripted-ordinary",
        "task.inspect",
        json!({"session": ordinary, "action": "list"}),
    );
    assert_eq!(denied["reply"], "rejected", "{denied:?}");
    assert_eq!(
        denied["error"]["code"], "task-views-unavailable",
        "{denied:?}"
    );
    scripted.close_stdin();
    assert_eq!(scripted.wait_exit(WAIT).code(), Some(0));

    let mut strict = StdioChild::spawn(
        "task-reject-strict",
        &["--strict-tools", "--tools-root", workspace_arg],
        &[],
    );
    strict.handshake();
    let rejected = send_reply(
        &mut strict,
        "create-strict-tasks",
        "session.create-tasks",
        json!({}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    strict.close_stdin();
    assert_eq!(strict.wait_exit(WAIT).code(), Some(0));

    let mut unrestricted = StdioChild::spawn(
        "task-reject-unrestricted",
        &[
            "--tools-root",
            workspace_arg,
            "--permission-mode",
            "unrestricted",
        ],
        &[],
    );
    unrestricted.handshake();
    let rejected = send_reply(
        &mut unrestricted,
        "create-unrestricted-tasks",
        "session.create-tasks",
        json!({}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    unrestricted.close_stdin();
    assert_eq!(unrestricted.wait_exit(WAIT).code(), Some(0));

    let mut bare = StdioChild::spawn("task-reject-no-root", &[], &[]);
    bare.handshake();
    let rejected = send_reply(
        &mut bare,
        "create-bare-tasks",
        "session.create-tasks",
        json!({}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    bare.close_stdin();
    assert_eq!(bare.wait_exit(WAIT).code(), Some(0));
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_views_list_output_stop_and_boundaries() {
    let workspace = TempDir::new("session-tasks-views-workspace");
    let pid_path = workspace.path.join("task.pid");
    let script = background_task_script(pid_path.to_string_lossy().into_owned());
    let fixture = spawn_task_child("session-tasks-views", &workspace, &[], script);
    let TaskChild {
        child,
        _mock,
        _config,
    } = fixture;
    let mut child = child;
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("task-views-v1"))
    );

    let session = create_task_session(&mut child, "create-tasks", "model-a");
    let task_id = start_background_task(&mut child, "start-task", &session);
    let process = wait_background_process(&pid_path, WAIT);
    assert!(process.alive(), "background command is still running");

    let list = send_reply(
        &mut child,
        "list-1",
        "task.inspect",
        json!({"session": session, "action": "list"}),
    );
    assert_eq!(list["reply"], "accepted", "{list:?}");
    let jobs = list["result"].as_array().expect("direct list array");
    assert_eq!(jobs.len(), 1, "{list:?}");
    assert_eq!(jobs[0]["task_id"], task_id.as_str());
    assert_eq!(jobs[0]["status"], "running", "{list:?}");
    assert!(
        jobs[0]["run"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "{list:?}"
    );
    assert!(
        jobs[0]["call"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "{list:?}"
    );
    let run_id = jobs[0]["run"].as_str().expect("run id").to_owned();

    let mut page = Value::Null;
    for _ in 0..100 {
        let reply = send_reply(
            &mut child,
            "output-1",
            "task.inspect",
            json!({
                "session": session,
                "action": "output",
                "task_id": task_id,
                "stream": "stdout",
                "offset": 0,
            }),
        );
        assert_eq!(reply["reply"], "accepted", "{reply:?}");
        page = reply["result"].clone();
        if page["text"]
            .as_str()
            .is_some_and(|text| text.contains("hello"))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(page.is_object(), "output result is a direct page: {page:?}");
    assert!(
        page["text"]
            .as_str()
            .is_some_and(|text| text.contains("hello")),
        "{page:?}"
    );
    for field in ["offset", "next", "end", "discarded"] {
        assert!(page[field].is_u64(), "{field}: {page:?}");
    }
    assert_eq!(page["truncated"], false, "{page:?}");
    let repeated = send_reply(
        &mut child,
        "output-repeat",
        "task.inspect",
        json!({
            "session": session,
            "action": "output",
            "task_id": task_id,
            "stream": "stdout",
            "offset": 0,
        }),
    );
    assert_eq!(repeated["result"], page, "output pages are repeatable");

    let stderr_page = send_reply(
        &mut child,
        "output-stderr",
        "task.inspect",
        json!({
            "session": session,
            "action": "output",
            "task_id": task_id,
            "stream": "stderr",
            "offset": 0,
        }),
    );
    assert_eq!(stderr_page["reply"], "accepted", "{stderr_page:?}");
    assert_eq!(stderr_page["result"]["text"], "", "{stderr_page:?}");

    for (label, fields, expected, code) in [
        (
            "invalid-action",
            json!({"session": session, "action": "wait", "task_id": task_id}),
            "rejected",
            "invalid-task-request",
        ),
        (
            "list-extra",
            json!({"session": session, "action": "list", "offset": 1}),
            "rejected",
            "invalid-task-request",
        ),
        (
            "output-bad-stream",
            json!({
                "session": session,
                "action": "output",
                "task_id": task_id,
                "stream": "bogus",
            }),
            "rejected",
            "invalid-task-request",
        ),
        (
            "stop-offset",
            json!({
                "session": session,
                "action": "stop",
                "task_id": task_id,
                "offset": 1,
            }),
            "rejected",
            "invalid-task-request",
        ),
        (
            "output-missing-task",
            json!({
                "session": session,
                "action": "output",
                "task_id": "t-missing",
            }),
            "stale",
            "unknown-target",
        ),
        (
            "unknown-session",
            json!({"session": "sess-unknown", "action": "list"}),
            "stale",
            "unknown-target",
        ),
    ] {
        let reply = send_reply(&mut child, label, "task.inspect", fields);
        assert_eq!(reply["reply"], expected, "{label}: {reply:?}");
        assert_eq!(reply["error"]["code"], code, "{label}: {reply:?}");
        assert!(reply.get("result").is_none(), "{label}: {reply:?}");
    }

    let other = create_task_session(&mut child, "create-other", "model-a");
    let empty = send_reply(
        &mut child,
        "other-list",
        "task.inspect",
        json!({"session": other, "action": "list"}),
    );
    assert_eq!(empty["reply"], "accepted", "{empty:?}");
    assert_eq!(empty["result"], json!([]));
    let foreign = send_reply(
        &mut child,
        "foreign-output",
        "task.inspect",
        json!({
            "session": other,
            "action": "output",
            "task_id": task_id,
        }),
    );
    assert_eq!(foreign["reply"], "stale", "{foreign:?}");
    assert_eq!(foreign["error"]["code"], "unknown-target", "{foreign:?}");
    let closed_other = send_reply(
        &mut child,
        "close-other",
        "session.close",
        json!({"session": other}),
    );
    assert_eq!(closed_other["reply"], "accepted", "{closed_other:?}");

    child.send_value(&request(
        "create-ordinary",
        "session.create",
        json!({"model": "model-a"}),
    ));
    let ordinary = child.wait_for_reply("create-ordinary", WAIT);
    assert_eq!(ordinary["reply"], "accepted", "{ordinary:?}");
    assert!(
        ordinary["result"].get("task_views").is_none(),
        "ordinary session create keeps its existing result: {ordinary:?}"
    );
    let ordinary_session = session_of(&ordinary);
    let denied = send_reply(
        &mut child,
        "ordinary-inspect",
        "task.inspect",
        json!({"session": ordinary_session, "action": "list"}),
    );
    assert_eq!(denied["reply"], "rejected", "{denied:?}");
    assert_eq!(
        denied["error"]["category"], "unsupported-capability",
        "{denied:?}"
    );
    assert_eq!(denied["error"]["code"], "task-views-unavailable");
    let closed_ordinary = send_reply(
        &mut child,
        "close-ordinary",
        "session.close",
        json!({"session": ordinary_session}),
    );
    assert_eq!(closed_ordinary["reply"], "accepted", "{closed_ordinary:?}");

    let stopped = send_reply(
        &mut child,
        "stop-task",
        "task.inspect",
        json!({
            "session": session,
            "action": "stop",
            "task_id": task_id,
        }),
    );
    assert_eq!(stopped["reply"], "accepted", "{stopped:?}");
    assert_eq!(stopped["result"]["task_id"], task_id.as_str());
    assert!(stopped["result"]["status"].is_string(), "{stopped:?}");
    let mut terminal = None;
    for attempt in 0..200 {
        let listed = send_reply(
            &mut child,
            &format!("list-after-stop-{attempt}"),
            "task.inspect",
            json!({"session": session, "action": "list"}),
        );
        assert_eq!(listed["reply"], "accepted", "{listed:?}");
        let jobs = listed["result"].as_array().expect("list array");
        let job = jobs
            .iter()
            .find(|job| job["task_id"] == task_id.as_str())
            .expect("stopped task remains inspectable");
        let status = job["status"].as_str().expect("task status");
        if !matches!(status, "running" | "stopping" | "cleanup_pending") {
            terminal = Some(status.to_owned());
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        terminal.as_deref(),
        Some("cancelled"),
        "stop reaches one terminal snapshot"
    );
    assert!(
        !process.alive(),
        "stop waits for and reaps the owned process group"
    );
    assert_eq!(
        list["result"][0]["run"],
        run_id.as_str(),
        "the task stays bound to its originating run"
    );

    let closed = send_reply(
        &mut child,
        "close-tasks",
        "session.close",
        json!({"session": session}),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_session_close_and_eof_wait_for_owned_process_groups() {
    for (label, close_session) in [("session-tasks-close", true), ("session-tasks-eof", false)] {
        let workspace = TempDir::new(label);
        let pid_path = workspace.path.join("task.pid");
        let script = background_task_script(pid_path.to_string_lossy().into_owned());
        let fixture = spawn_task_child(label, &workspace, &[], script);
        let TaskChild {
            child,
            _mock,
            _config,
        } = fixture;
        let mut child = child;
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT);
        let session = create_task_session(&mut child, "create-task", "model-a");
        let _task_id = start_background_task(&mut child, "start-task", &session);
        let process = wait_background_process(&pid_path, WAIT);
        assert!(process.alive(), "background command started");
        if close_session {
            let reply = send_reply(
                &mut child,
                "close-task",
                "session.close",
                json!({"session": session}),
            );
            assert_eq!(reply["reply"], "accepted", "{reply:?}");
            assert!(
                !process.alive(),
                "session.close must stop and reap the process group before replying"
            );
            child.close_stdin();
            assert_eq!(child.wait_exit(WAIT).code(), Some(0));
        } else {
            child.close_stdin();
            assert_eq!(child.wait_exit(WAIT).code(), Some(0));
            assert!(
                !process.alive(),
                "stdio EOF must stop and reap the process group before exiting"
            );
        }
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn workspace_removal_revokes_task_views_and_reaps_owned_processes() {
    let workspace = TempDir::new("session-tasks-workspace-gone");
    let pid_path = workspace.path.join("task.pid");
    let script = background_task_script(pid_path.to_string_lossy().into_owned());
    let fixture = spawn_task_child("session-tasks-workspace-gone", &workspace, &[], script);
    let TaskChild {
        child,
        _mock,
        _config,
    } = fixture;
    let mut child = child;
    child.send_value(&hello(1, 1));
    child.wait_for_kind("ready", WAIT);
    let session = create_task_session(&mut child, "create-task", "model-a");
    let task_id = start_background_task(&mut child, "start-task", &session);
    let process = wait_background_process(&pid_path, WAIT);
    assert!(process.alive(), "background command started");

    std::fs::remove_dir_all(&workspace.path).expect("workspace root removal");
    let denied = send_reply(
        &mut child,
        "inspect-after-removal",
        "task.inspect",
        json!({"session": session, "action": "list"}),
    );
    assert_eq!(denied["reply"], "rejected", "{denied:?}");
    assert_eq!(
        denied["error"]["category"], "unsupported-capability",
        "{denied:?}"
    );
    assert_eq!(
        denied["error"]["code"], "task-views-unavailable",
        "{denied:?}"
    );
    let denied_stop = send_reply(
        &mut child,
        "stop-after-removal",
        "task.inspect",
        json!({"session": session, "action": "stop", "task_id": task_id}),
    );
    assert_eq!(denied_stop["reply"], "rejected", "{denied_stop:?}");
    assert_eq!(
        denied_stop["error"]["code"], "task-views-unavailable",
        "{denied_stop:?}"
    );
    let deadline = Instant::now() + WAIT;
    while process.alive() {
        assert!(
            Instant::now() < deadline,
            "workspace revocation must cancel and reap the owned process group"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let closed = send_reply(
        &mut child,
        "close-after-removal",
        "session.close",
        json!({"session": session}),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn stalled_stdout_teardown_reaps_owned_process_group() {
    let workspace = TempDir::new("session-tasks-stall-workspace");
    let pid_path = workspace.path.join("task.pid");
    let pid_text = pid_path.to_string_lossy().into_owned();
    let background = background_command_args(&pid_text);
    let script = move |request: &Value| {
        let last = request["messages"]
            .as_array()
            .and_then(|messages| messages.last())
            .cloned()
            .unwrap_or(Value::Null);
        if last["role"] == "tool" {
            return text_sse("done");
        }
        if last["role"] == "user"
            && last["content"]
                .as_str()
                .is_some_and(|text| text.contains("flood"))
        {
            return repeated_text_sse(200, 1024);
        }
        tool_call_sse("call-task", "host_exec", &background)
    };
    let fixture = spawn_task_child(
        "session-tasks-stall",
        &workspace,
        &[("NXA_STDIO_STALL_TIMEOUT_MS", "200")],
        script,
    );
    let TaskChild {
        child,
        _mock,
        _config,
    } = fixture;
    let mut child = child;
    child.send_value(&hello(1, 1));
    child.wait_for_kind("ready", WAIT);
    let session = create_task_session(&mut child, "create-task", "model-a");
    let _task_id = start_background_task(&mut child, "start-task", &session);
    let process = wait_background_process(&pid_path, WAIT);
    assert!(process.alive(), "background command started");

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
    assert_eq!(child.wait_exit(Duration::from_secs(8)).code(), Some(1));
    assert!(
        !process.alive(),
        "stalled stdout teardown must reap owned process groups before exit"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn permission_mode_startup_rejects_conflicts_disabled_tools_and_container() {
    let workspace = TempDir::new("permission-mode-workspace");
    let root = workspace.path.to_str().expect("workspace path");
    let output = startup_output(
        "permission-mode-no-root",
        &["--permission-mode", "development"],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode requires enabled local tools");

    let output = startup_output(
        "permission-mode-offline",
        &[
            "--tools-root",
            root,
            "--permission-mode",
            "unrestricted",
            "--network",
            "disabled",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(
        &output,
        "unrestricted permission mode requires enabled tool networking",
    );

    let output = startup_output(
        "permission-mode-conflict",
        &[
            "--tools-root",
            root,
            "--strict-tools",
            "--permission-mode",
            "development",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode conflicts with strict tools");

    let output = startup_output(
        "permission-mode-container",
        &[
            "--tools-root",
            root,
            "--permission-mode",
            "development",
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(
        &output,
        "container execution cannot be combined with --permission-mode",
    );

    let settings_dir = TempDir::new("permission-mode-settings");
    let base = settings_dir.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"tools":{"permission_mode":"development"}}}"#,
    )
    .unwrap();
    let output = startup_output(
        "permission-mode-settings-conflict",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root,
            "--strict-tools",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode conflicts with strict tools");

    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"server_tools":"real"}}}"#,
    )
    .unwrap();
    let output = startup_output(
        "permission-mode-disabled-tools",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--permission-mode",
            "development",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode requires enabled local tools");

    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .unwrap();
    let output = startup_output(
        "permission-mode-configured-container",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root,
            "--permission-mode",
            "development",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode requires enabled local tools");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn mixed_legacy_strict_active_layers_preserve_default_and_cli_mode_rules() {
    let workspace = TempDir::new("mixed-strict-workspace");
    let root = workspace.path.to_str().expect("workspace path");
    let settings = TempDir::new("mixed-strict-settings");
    let base = settings.path.join("base.json");
    let overlay = settings.path.join("overlay.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
    )
    .unwrap();
    std::fs::write(
        &overlay,
        br#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
    )
    .unwrap();
    let base = base.to_str().expect("base path");
    let overlay = overlay.to_str().expect("overlay path");

    for (extra, expected) in [
        (Vec::new(), "development"),
        (vec!["--permission-mode", "strict"], "strict"),
    ] {
        let mut args = vec![
            "--base-config",
            base,
            "--config-overlay",
            overlay,
            "--tools-root",
            root,
            "--scripted-provider",
        ];
        args.extend(extra);
        let mut child = StdioChild::spawn("mixed-strict-ready", &args, &[]);
        child.send_value(&hello(1, 1));
        let ready = child.wait_for_kind("ready", WAIT);
        assert_eq!(ready["workspace"]["execution"], "local", "{ready:?}");
        assert_eq!(
            ready["execution"],
            json!({"backend": "local", "permission_mode": expected}),
            "{ready:?}"
        );
        child.close_stdin();
        assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    }

    for mode in ["development", "unrestricted"] {
        let output = startup_output(
            "mixed-strict-conflict",
            &[
                "--base-config",
                base,
                "--config-overlay",
                overlay,
                "--tools-root",
                root,
                "--network",
                "enabled",
                "--permission-mode",
                mode,
            ],
            &[],
        );
        assert_startup_failure(&output, "permission mode conflicts with strict tools");
    }
}

#[test]
fn launch_server_tools_default_does_not_enable_headless_tools() {
    let settings = TempDir::new("launch-server-tools");
    let base = settings.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"server_tools":"real"}}}"#,
    )
    .expect("base settings write");
    let mut child = StdioChild::spawn(
        "server-tools-disabled",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--scripted-provider",
        ],
        &[],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["workspace"]["root"], Value::Null);
    assert_eq!(ready["workspace"]["execution"], "local");
    assert_eq!(
        ready["execution"],
        json!({"backend": "none", "permission_mode": null})
    );
    child.send_value(&request("create-disabled", "session.create", json!({})));
    let created = child.wait_for_reply("create-disabled", WAIT);
    assert_eq!(created["reply"], "accepted", "{created:?}");
    assert_eq!(created["result"]["writable"], false, "{created:?}");
    assert_eq!(created["result"]["helpers"], false, "{created:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn ready_reports_local_permission_modes() {
    let workspace = TempDir::new("ready-permission-modes");
    let root = workspace.path.to_str().expect("workspace path");
    for (extra, expected) in [
        (Vec::new(), "development"),
        (vec!["--strict-tools"], "strict"),
        (vec!["--permission-mode", "strict"], "strict"),
        (vec!["--permission-mode", "development"], "development"),
        (vec!["--permission-mode", "unrestricted"], "unrestricted"),
    ] {
        let mut args = vec!["--scripted-provider", "--tools-root", root];
        args.extend(extra);
        let mut child = StdioChild::spawn("ready-permission", &args, &[]);
        child.send_value(&hello(1, 1));
        let ready = child.wait_for_kind("ready", WAIT);
        assert_eq!(ready["workspace"]["execution"], "local");
        assert!(ready["workspace"]["root"].as_str().is_some(), "{ready:?}");
        assert_eq!(
            ready["execution"],
            json!({"backend": "local", "permission_mode": expected}),
            "{ready:?}"
        );
        child.close_stdin();
        assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn unrestricted_permission_mode_runs_native_tools_without_approvals() {
    let outside = TempDir::new("unrestricted-outside");
    let outside_file = outside.path.join("outside.txt");
    let outside_arg = outside_file.to_str().expect("outside path").to_owned();
    let mock = MockChat::spawn_scripted(move |request| {
        let tool_results = request["messages"]
            .as_array()
            .map(|messages| {
                messages
                    .iter()
                    .filter(|message| message["role"] == "tool")
                    .count()
            })
            .unwrap_or(0);
        match tool_results {
            0 => tool_call_sse(
                "write-outside",
                "host_write",
                &json!({"path": outside_arg, "content": "outside-written"}),
            ),
            1 => tool_call_sse(
                "exec-native",
                "host_exec",
                &json!({"argv": ["/bin/sh", "-c", "printf native-ok"]}),
            ),
            _ => text_sse("done"),
        }
    });
    let workspace = TempDir::new("unrestricted-workspace");
    let config_dir = TempDir::new("unrestricted-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = spawn_live_child(
        "unrestricted-native",
        &config,
        &workspace.path,
        &["--permission-mode", "unrestricted"],
    );
    child.handshake();
    let (session, created) =
        create_session_with_model(&mut child, "create-unrestricted", "model-a");
    assert_eq!(created["result"]["writable"], true, "{created:?}");
    let run = submit(&mut child, "submit-unrestricted", &session, "native");
    let events = collect_run_events(&mut child, &run);
    assert!(
        events
            .iter()
            .all(|event| event["payload"]["type"] != "approval-required"),
        "unrestricted mode must not request approval: {events:?}"
    );
    let finished: Vec<_> = events
        .iter()
        .filter(|event| event["payload"]["type"] == "tool-finished")
        .collect();
    assert_eq!(finished.len(), 2, "{events:?}");
    assert!(
        finished
            .iter()
            .all(|event| event["payload"]["outcome"]["status"] == "Succeeded"),
        "{events:?}"
    );
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "completed"
    );
    assert_eq!(
        std::fs::read_to_string(&outside_file).expect("outside file written"),
        "outside-written"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    let stderr = child.stderr();
    assert!(
        stderr.contains("permission_mode=unrestricted"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("SECURITY WARNING: unrestricted native execution"),
        "stderr: {stderr}"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn unrestricted_permission_mode_still_denies_read_only_mutations() {
    let workspace = TempDir::new("unrestricted-readonly-workspace");
    std::fs::write(workspace.path.join("out.txt"), "before").expect("fixture file");
    let mock = MockChat::spawn_scripted(|request| {
        let has_result = request["messages"]
            .as_array()
            .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
        if has_result {
            text_sse("done")
        } else {
            tool_call_sse(
                "write",
                "host_write",
                &json!({"path": "out.txt", "content": "changed"}),
            )
        }
    });
    let config_dir = TempDir::new("unrestricted-readonly-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = spawn_live_child(
        "unrestricted-readonly",
        &config,
        &workspace.path,
        &["--permission-mode", "unrestricted"],
    );
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-readonly", "model-a");
    child.send_value(&request(
        "submit-readonly",
        "submit",
        json!({
            "session": session,
            "request": "req-readonly",
            "input": "write",
            "profile": "stdio-test",
            "read_only": true,
        }),
    ));
    let accepted = child.wait_for_reply("submit-readonly", WAIT);
    assert_eq!(accepted["reply"], "accepted", "{accepted:?}");
    let run = accepted["result"]["run"].as_str().expect("run").to_owned();
    let events = collect_run_events(&mut child, &run);
    assert!(
        events
            .iter()
            .all(|event| event["payload"]["type"] != "approval-required"),
        "read-only runs never prompt even under unrestricted mode: {events:?}"
    );
    assert!(
        events.iter().any(|event| {
            event["payload"]["type"] == "tool-finished"
                && event["payload"]["outcome"]["status"] == "Denied"
                && event["payload"]["outcome"]["effect"] == "NotStarted"
        }),
        "{events:?}"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("out.txt")).expect("fixture file"),
        "before"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
