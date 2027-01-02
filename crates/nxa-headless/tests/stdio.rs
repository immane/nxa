#![forbid(unsafe_code)]

//! End-to-end coverage for `nxa-headless --stdio`.
//!
//! Every child runs with an isolated `HOME`/`XDG_CONFIG_HOME` so no user
//! configuration is read. Every wait is bounded; a stuck child is killed and
//! the test fails with the captured stderr.

#[path = "stdio/approval.rs"]
mod approval;
#[path = "stdio/configuration.rs"]
mod configuration;
#[path = "stdio/container.rs"]
mod container;
#[path = "stdio/events.rs"]
mod events;
#[path = "stdio/history.rs"]
mod history;
#[path = "stdio/protocol.rs"]
mod protocol;
#[path = "stdio/session.rs"]
mod session;
#[path = "stdio/tasks.rs"]
mod tasks;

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
