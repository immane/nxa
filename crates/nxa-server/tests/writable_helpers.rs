//! Gated loopback provider workflow. No service, credentials, or sleep.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use nxa_config::{AdapterKind, CredentialRef, ModelEntry, ProviderProfile, UserConfig};
use nxa_server::{Server, ToolsMode};
use serde_json::{Value, json};

use super::tools_real::{FixtureRoot, post, round_trip, tool_outcomes};

const WAIT: Duration = Duration::from_secs(10);

struct Listener {
    port: u16,
    worker: Option<thread::JoinHandle<()>>,
    stop: mpsc::Sender<()>,
}

impl Listener {
    fn start(handler: impl Fn(TcpStream) + Send + Sync + 'static) -> Self {
        let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let (stop, ending) = mpsc::channel();
        let handler = Arc::new(handler);
        let worker = thread::spawn(move || {
            for stream in socket.incoming() {
                if ending.try_recv().is_ok() {
                    break;
                }
                let handler = handler.clone();
                thread::spawn(move || handler(stream.unwrap()));
            }
        });
        Self {
            port,
            worker: Some(worker),
            stop,
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        let _ = self.worker.take().unwrap().join();
    }
}

struct Request(TcpStream, Value);

impl Request {
    fn read(mut stream: TcpStream) -> Self {
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut input = BufReader::new(&mut stream);
        let mut length = None;
        loop {
            let mut line = String::new();
            assert_ne!(input.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = Some(value.trim().parse().unwrap());
            }
        }
        let mut bytes = vec![0; length.unwrap()];
        input.read_exact(&mut bytes).unwrap();
        let request = serde_json::from_slice(&bytes).unwrap();
        Self(stream, request)
    }

    fn model(&self) -> &str {
        self.1["model"].as_str().unwrap()
    }

    fn last(&self) -> &str {
        self.1["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
    }

    fn tool_output(&self, name: &str) -> Value {
        serde_json::from_str(self.last()).unwrap_or_else(|_| panic!("{name}: {}", self.last()))
    }

    fn offers_edits(&self) -> bool {
        self.1["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["function"]["name"] == "delegate_start")
            .and_then(|tool| tool["function"]["parameters"]["properties"].get("files"))
            .is_some()
    }

    fn send(mut self, status: u16, body: Value) {
        let data = body.to_string();
        write!(self.0, "HTTP/1.1 {status} Fixture\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{data}", data.len()).unwrap();
    }

    fn calls(self, tools: Vec<Value>) {
        self.send(200, json!({"choices":[{"message":{"role":"assistant","tool_calls":tools},"finish_reason":"tool_calls"}],
            "usage":{"prompt_tokens":10,"completion_tokens":3}}));
    }

    fn answer(self) {
        self.send(200, json!({"choices":[{"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":10,"completion_tokens":3}}));
    }
}

fn call(id: &str, tool: &str, args: Value) -> Value {
    json!({"id":id,"type":"function","function":{"name":tool,"arguments":args.to_string()}})
}

fn start(id: &str, model: &str, files: &[&str]) -> Value {
    call(
        id,
        "delegate_start",
        json!({"role":"edit","task":id,"model":model,"files":files}),
    )
}

fn patch(id: &str, path: &str, old: &str, new: &str) -> Value {
    call(
        id,
        "host_patch",
        json!({"path":path,"old_text":old,"new_text":new}),
    )
}

struct Fixture {
    web: Listener,
    upstream: Receiver<Request>,
    _mock: Listener,
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    server: Arc<Server>,
    _executor: tokio::runtime::Runtime,
    root: FixtureRoot,
    _private: FixtureRoot,
}

fn mock_provider(private: &FixtureRoot) -> (UserConfig, Receiver<Request>, Listener) {
    let (reports, upstream) = mpsc::channel();
    let mock = Listener::start(move |socket| {
        reports.send(Request::read(socket)).unwrap();
    });
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new(
                "mock",
                "Mock",
                AdapterKind::Direct,
                Some(format!("http://127.0.0.1:{}/v1", mock.port)),
                CredentialRef::stored("mock").unwrap(),
                "parent",
            )
            .unwrap(),
        )
        .unwrap();
    for id in ["parent", "front", "back"] {
        config
            .add_model(ModelEntry::new(id, "mock", id).unwrap())
            .unwrap();
    }
    nxa_config::store_stored_credential_at(&private.0.join("credentials.json"), "mock", "fixture")
        .unwrap();
    (config, upstream, mock)
}

impl Fixture {
    fn new(strict: bool, max_output: usize) -> Self {
        Self::configured(
            strict,
            max_output,
            nxa_config::ServerSettings::default().session_idle_seconds,
        )
    }

    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    fn new_with_idle(strict: bool, max_output: usize, session_idle_seconds: u64) -> Self {
        Self::configured(strict, max_output, session_idle_seconds)
    }

    fn configured(strict: bool, max_output: usize, session_idle_seconds: u64) -> Self {
        let root = FixtureRoot::new();
        let private = FixtureRoot::new();
        let (config, upstream, mock) = mock_provider(&private);
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        let mut server = Server::scripted_for_tests(executor.handle().clone());
        server.set_config(config, Some(private.0.join("config.json")));
        server
            .set_limits(nxa_core::Limits {
                max_tool_output_bytes: max_output,
                ..nxa_core::Limits::m0_test()
            })
            .unwrap();
        server
            .set_server_settings(&nxa_config::ServerSettings {
                exploration_models: vec!["front".into(), "back".into()],
                session_idle_seconds,
                ..Default::default()
            })
            .unwrap();
        server
            .set_tools_mode(if strict {
                ToolsMode::RealFiles {
                    root: root.0.clone(),
                }
            } else {
                ToolsMode::Development {
                    root: root.0.clone(),
                }
            })
            .unwrap();
        server.set_auth_token(&"a".repeat(64)).unwrap();
        let server = Arc::new(server);
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        let kept_server = Arc::clone(&server);
        let web = Listener::start(move |socket| server.handle_connection(socket));
        Self {
            web,
            upstream,
            _mock: mock,
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            server: kept_server,
            _executor: executor,
            root,
            _private: private,
        }
    }

    fn request(&self) -> Request {
        self.upstream.recv_timeout(WAIT).expect("provider request")
    }

    fn post(&self, path: &str, value: Value) -> (u16, Value) {
        post(self.web.port, path, &value.to_string())
    }

    fn get(&self, path: &str, token: char) -> (u16, Value) {
        round_trip(
            self.web.port,
            &format!(
                "GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{}\r\nauthorization: Bearer {}\r\n\r\n",
                self.web.port,
                token.to_string().repeat(64),
            ),
        )
    }

    fn session(&self, project: bool, delegation: bool, writable: bool) -> String {
        let mut body = json!({"provider":"mock","model":"parent","delegation":delegation});
        if project {
            body["project"] = json!("default");
        }
        let (status, response) = self.post("/sessions", body);
        assert_eq!(status, 201, "{response}");
        assert_eq!(response["writable_helpers"], writable);
        response["session"].as_str().unwrap().into()
    }

    fn submit(&self, session: &str, body: Value) -> String {
        let (status, response) = self.post(&format!("/sessions/{session}/runs"), body);
        assert_eq!(status, 201, "{response}");
        response["run"].as_str().unwrap().into()
    }

    fn drain(&self, session: &str, run: &str, count: usize) -> Vec<Value> {
        tool_outcomes(self.web.port, session, run, count)
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
#[test]
fn background_command_collects_after_parent_run_and_hides_controls_in_plan() {
    let f = Fixture::new(false, 8192);
    let session = f.session(true, false, false);
    let port = f.web.port;
    let execute = |tool: &str, args: Value, fail_parent: bool| {
        let run = f.submit(&session, json!({"input":"command"}));
        let request = f.request();
        request.calls(vec![call("operation", tool, args)]);
        thread::scope(|scope| {
            let drain = scope.spawn(|| {
                let mut approvals = 0;
                super::tools_real::observe_tools(port, &session, &run, 1, |event| {
                    if event["kind"] == "approval-required" {
                        approvals += 1;
                        let detail = &event["detail"];
                        if tool == "host_exec" {
                            assert!(
                                detail.to_string().contains("may continue after this run"),
                                "{detail}"
                            );
                        }
                        let body = json!({"approval":detail["approval"],"call":detail["call"]});
                        assert_eq!(
                            post(
                                port,
                                &format!("/sessions/{session}/runs/{run}/approve"),
                                &body.to_string()
                            )
                            .0,
                            200
                        );
                    }
                });
                assert_eq!(approvals, 1);
            });
            let next = f.request();
            let result = next.tool_output(tool);
            if fail_parent {
                next.send(
                    400,
                    json!({"error":{"message":"fixture rejected follow-up"}}),
                );
            } else {
                next.answer();
            }
            drain.join().unwrap();
            result
        })
    };
    let receipt = execute(
        "host_exec",
        json!({"background":true,"argv":["/bin/sh","-c","while [ ! -f release ]; do /bin/sleep 0.05; done; exit 7"]}),
        false,
    );
    assert_eq!(receipt["started"], true);
    let running = execute(
        "task",
        json!({"action":"wait","timeout_ms":0,"task_id":receipt["task_id"]}),
        false,
    );
    assert_eq!(running["status"], "running");
    std::fs::write(f.root.0.join("release"), "").unwrap();
    let result = execute(
        "task",
        json!({"action":"wait","task_id":receipt["task_id"]}),
        false,
    );
    assert_eq!(result["exit_code"], 7);
    let abandoned = execute(
        "host_exec",
        json!({"background":true,"argv":["/bin/sleep","20"]}),
        true,
    );
    let cancelled = execute(
        "task",
        json!({"action":"wait","task_id":abandoned["task_id"]}),
        false,
    );
    assert_eq!(cancelled["status"], "cancelled");
    let run = f.submit(&session, json!({"input":"plan","mode":"read_only"}));
    let request = f.request();
    assert!(
        !request.1["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| matches!(t["function"]["name"].as_str(), Some("task" | "host_exec")))
    );
    request.answer();
    f.drain(&session, &run, 0);
}

#[test]
fn task_delivery_requires_eligible_host_and_explicit_negotiation() {
    let f = Fixture::new(true, 8192);
    let body =
        json!({"provider":"mock","model":"parent","project":"default","task_completions":true});
    assert_eq!(f.post("/sessions", body).0, 409);
    let session = f.session(true, false, false);
    let run = f.submit(&session, json!({"input":"ordinary session"}));
    let request = f.request();
    assert!(request.1["tools"].as_array().unwrap().iter().all(|tool| {
        tool["function"]["name"] != "host_exec"
            || tool["function"]["parameters"]["properties"]
                .get("delivery")
                .is_none()
    }));
    request.answer();
    f.drain(&session, &run, 0);
}

#[cfg(all(feature = "session-tasks-internal", target_os = "macos"))]
#[test]
fn background_command_server_shutdown_and_project_revocation_reap_live_jobs() {
    use nxa_server::projects::ProjectCatalog;
    use std::process::{Child, Command, Stdio};

    struct ServerChild(Child);
    impl Drop for ServerChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !condition() {
            assert!(Instant::now() < deadline, "process transition timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn alive(pid: u32) -> bool {
        Command::new("/bin/kill")
            .arg("-0")
            .arg(pid.to_string())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    let private = FixtureRoot::new();
    let root = FixtureRoot::new();
    let project = FixtureRoot::new();
    let catalog_path = private.0.join("projects.json");
    let mut catalog = ProjectCatalog::default();
    let id = catalog.add("External", &project.0).unwrap().id;
    catalog.save(&catalog_path).unwrap();
    let (config, upstream, _mock) = mock_provider(&private);
    let path = private.0.join("config.json");
    nxa_config::save(&config, &path).unwrap();
    let mut server = ServerChild(
        Command::new(env!("CARGO_BIN_EXE_nxa-server"))
            .args(["--port", "0", "--tools", "real", "--tools-root"])
            .arg(&root.0)
            .arg("--config")
            .arg(path)
            .args(["--auth-token-env", "NXA_TEST_SERVER_TOKEN"])
            .env("NXA_TEST_SERVER_TOKEN", "a".repeat(64))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = server.0.stderr.take().unwrap();
    let (ready, wait) = mpsc::sync_channel(1);
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(port) = line
                .strip_prefix("nxa-server: embedded web client at http://127.0.0.1:")
                .and_then(|suffix| suffix.strip_suffix('/'))
                .and_then(|port| port.parse::<u16>().ok())
            {
                let _ = ready.try_send(port);
            }
        }
    });
    let port = wait.recv_timeout(WAIT).expect("server ready");
    let get = |path: &str| {
        round_trip(
            port,
            &format!(
                "GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {}\r\n\r\n",
                "a".repeat(64)
            ),
        )
    };
    assert_eq!(get("/health").1["task_views"], true);
    let launch = |project: &str, root: &FixtureRoot| {
        let (status, created) = post(
            port,
            "/sessions",
            &json!({
                "provider":"mock", "model":"parent", "project":project, "delegation":false
            })
            .to_string(),
        );
        assert_eq!(status, 201, "{created}");
        let session = created["session"].as_str().unwrap().to_owned();
        let runs = format!("/sessions/{session}/runs");
        let (status, accepted) = post(port, &runs, r#"{"input":"start"}"#);
        assert_eq!(status, 201, "{accepted}");
        let run = accepted["run"].as_str().unwrap().to_owned();
        upstream.recv_timeout(WAIT).unwrap().calls(vec![call(
            "start",
            "host_exec",
            json!({
                "background":true,"argv":["/bin/sh","-c","echo $$ > pid; exec /bin/sleep 60"]
            }),
        )]);
        let receipt = thread::scope(|scope| {
            let drain = scope.spawn(|| {
                super::tools_real::observe_tools(port, &session, &run, 1, |event| {
                    if event["kind"] == "approval-required" {
                        let detail = &event["detail"];
                        let body = json!({"approval":detail["approval"],"call":detail["call"]});
                        assert_eq!(
                            post(port, &format!("{runs}/{run}/approve"), &body.to_string()).0,
                            200
                        );
                    }
                })
            });
            let next = upstream.recv_timeout(WAIT).unwrap();
            let receipt = next.tool_output("host_exec");
            assert_eq!(receipt["started"], true);
            next.answer();
            drain.join().unwrap();
            receipt
        });
        let pid = || {
            std::fs::read_to_string(root.0.join("pid"))
                .ok()?
                .trim()
                .parse::<u32>()
                .ok()
        };
        until(|| pid().is_some_and(alive));
        (
            session,
            receipt["task_id"].as_str().unwrap().to_owned(),
            pid().unwrap(),
        )
    };
    let (local_session, local_task, local) = launch("default", &root);
    let (external_session, external_task, external) = launch(&id, &project);
    let has_task = |body: &Value, task: &str| {
        body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["task_id"].as_str() == Some(task))
    };
    let (status, local_tasks) = get(&format!("/sessions/{local_session}/tasks"));
    assert_eq!(status, 200, "{local_tasks}");
    assert!(has_task(&local_tasks, &local_task), "{local_tasks}");
    let (status, external_tasks) = get(&format!("/sessions/{external_session}/tasks"));
    assert_eq!(status, 200, "{external_tasks}");
    assert!(
        has_task(&external_tasks, &external_task),
        "{external_tasks}"
    );
    assert_eq!(
        get(&format!(
            "/sessions/{local_session}/tasks/{external_task}/output?stream=stdout&offset=0"
        ))
        .0,
        404
    );
    assert_eq!(
        post(
            port,
            &format!("/sessions/{local_session}/tasks/{external_task}/stop"),
            "{}"
        )
        .0,
        404
    );
    catalog.remove(&id).unwrap();
    catalog.save(&catalog_path).unwrap();
    until(|| !alive(external));
    assert!(
        alive(local),
        "revocation must be scoped to the affected project"
    );
    assert_eq!(get(&format!("/sessions/{external_session}/tasks")).0, 409);
    assert_eq!(
        get(&format!(
            "/sessions/{external_session}/tasks/{external_task}/output?stream=stdout&offset=0"
        ))
        .0,
        409
    );
    assert_eq!(
        post(
            port,
            &format!("/sessions/{external_session}/tasks/{external_task}/stop"),
            "{}"
        )
        .0,
        409
    );
    let (status, local_tasks) = get(&format!("/sessions/{local_session}/tasks"));
    assert_eq!(status, 200, "{local_tasks}");
    assert!(has_task(&local_tasks, &local_task), "{local_tasks}");
    assert!(
        Command::new("/bin/kill")
            .arg("-TERM")
            .arg(server.0.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    until(|| server.0.try_wait().unwrap().is_some());
    assert!(server.0.wait().unwrap().success());
    assert!(!alive(local), "server exited before reaping its command");
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
#[test]
fn command_queue_delivers_one_tool_free_follow_up_without_logs() {
    check_command_follow_up(Request::answer, "completed");
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
#[test]
fn command_queue_never_retries_a_charged_follow_up() {
    check_command_follow_up(
        |request| {
            request.send(200, json!({
        "choices":[{"message":{"role":"assistant","content":"partial"},"finish_reason":"length"}],
        "usage":{"prompt_tokens":10,"completion_tokens":3}
    }))
        },
        "limit-reached",
    );
    check_command_follow_up(
        |request| request.send(503, json!({"error":{"message":"busy"}})),
        "failed",
    );
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn check_command_follow_up(reply: impl FnOnce(Request), expected: &str) {
    let f = Fixture::new(false, 8192);
    let (status, created) = f.post(
        "/sessions",
        json!({"provider":"mock","model":"parent","project":"default","task_completions":true}),
    );
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["task_completions"], true);
    let session = created["session"].as_str().unwrap();
    let run = f.submit(session, json!({"input":"queue command"}));
    let request = f.request();
    request.calls(vec![call("queued","host_exec",json!({"background":true,"delivery":"queue","argv":["/bin/sh","-c","printf private-log; exit 7"]}))]);
    let port = f.web.port;
    let receipt = thread::scope(|scope| {
        let drain = scope.spawn(|| {
            super::tools_real::observe_tools(port, session, &run, 1, |event| {
                if event["kind"] == "approval-required" {
                    let detail = &event["detail"];
                    assert_eq!(detail["scope"], "exec:background:queue");
                    assert!(
                        detail["args_preview"]
                            .as_str()
                            .unwrap()
                            .contains("usage charges")
                    );
                    let body = json!({"approval":detail["approval"],"call":detail["call"]});
                    assert_eq!(
                        post(
                            port,
                            &format!("/sessions/{session}/runs/{run}/approve"),
                            &body.to_string()
                        )
                        .0,
                        200
                    );
                }
            });
        });
        let next = f.request();
        let result = next.tool_output("host_exec");
        next.answer();
        drain.join().unwrap();
        result
    });
    let follow_up = f.request();
    assert!(
        follow_up
            .1
            .get("tools")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
    );
    let text = follow_up.last();
    assert!(text.contains("background_command_completion"), "{text}");
    assert!(text.contains(receipt["task_id"].as_str().unwrap()));
    assert!(!text.contains("private-log"));
    let (_, inbox) = f.get(&format!("/sessions/{session}/inbox"), 'a');
    let recent = inbox["recent"].as_array().unwrap();
    assert_eq!(recent.len(), 1, "{inbox}");
    let summary: Value = serde_json::from_str(recent[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(summary["exit_code"], 7);
    assert_eq!(summary["run"], run);
    assert_eq!(summary["task_id"], receipt["task_id"]);
    reply(follow_up);
    super::tools_real::observe_tools(
        port,
        session,
        recent[0]["run"].as_str().unwrap(),
        0,
        |event| {
            if event["kind"] == "run-finished" {
                assert_eq!(event["detail"]["outcome"], expected, "{event}");
            }
        },
    );
    assert!(
        f.upstream.try_recv().is_err(),
        "unexpected second model request"
    );
}

#[test]
fn writable_helpers_default_on_for_eligible_tasks_and_opt_out_is_checked_on_queue() {
    let f = Fixture::new(false, 8192);
    let session = f.session(true, true, true);
    let runs = format!("/sessions/{session}/runs");
    for (body, status) in [
        (json!({"input":"task","allow_helper_edits":"true"}), 400),
        (
            json!({"input":"task","mode":"read_only","allow_helper_edits":true}),
            409,
        ),
        (
            json!({"input":"task","delivery":"steer","run":"r1","submission_id":"steer","allow_helper_edits":true}),
            409,
        ),
    ] {
        assert_eq!(f.post(&runs, body).0, status);
    }
    for ineligible in [f.session(true, false, false), f.session(false, true, false)] {
        assert_eq!(
            f.post(
                &format!("/sessions/{ineligible}/runs"),
                json!({"input":"task","allow_helper_edits":true})
            )
            .0,
            409
        );
    }
    let run = f.submit(&session, json!({"input":"default"}));
    let request = f.request();
    assert!(request.offers_edits());
    request.calls(vec![call(
        "invalid-role-enabled",
        "delegate_start",
        json!({"role":"invalid","task":"test role guidance"}),
    )]);
    let next = f.request();
    assert_eq!(
        next.last(),
        "unsupported exploration role; use explore, propose, or edit"
    );
    next.answer();
    f.drain(&session, &run, 1);

    let run = f.submit(
        &session,
        json!({"input":"opt out","allow_helper_edits":false}),
    );
    let request = f.request();
    assert!(!request.offers_edits());
    request.calls(vec![
        start("forged", "front", &["a"]),
        call(
            "edit-role-disabled",
            "delegate_start",
            json!({"role":"EDIT","task":"test role guidance"}),
        ),
    ]);
    let next = f.request();
    assert_eq!(next.model(), "parent");
    assert!(next.1["messages"].as_array().unwrap().iter().any(|row| {
        row["role"] == "tool" && row["content"] == "argument has an undeclared property"
    }));
    assert_eq!(
        next.last(),
        "unsupported exploration role; use explore or propose"
    );
    let waiting = json!({"input":"next","delivery":"queue","submission_id":"once"});
    assert_eq!(f.post(&runs, waiting.clone()).0, 202);
    assert_eq!(f.post(&runs, waiting.clone()).0, 202);
    let mut changed = waiting;
    changed["allow_helper_edits"] = json!(false);
    assert_eq!(f.post(&runs, changed).0, 409);
    let (_, inbox) = f.get(&format!("/sessions/{session}/inbox"), 'a');
    assert_eq!(inbox["items"][0]["allow_helper_edits"], true);
    next.answer();
    f.drain(&session, &run, 2);
    let queued = f.request();
    assert!(queued.offers_edits());
    queued.answer();

    let strict = Fixture::new(true, 8192);
    let session = strict.session(true, true, false);
    assert_eq!(
        strict
            .post(
                &format!("/sessions/{session}/runs"),
                json!({"input":"task","allow_helper_edits":true})
            )
            .0,
        409
    );
}

#[test]
fn writable_helpers_edit_front_and_back_collect_partial_receipts_and_parent_runs_tests() {
    let f = Fixture::new(false, 8192);
    let write = |path, text| std::fs::write(f.root.0.join(path), text).unwrap();
    write("frontend.txt", "before\n");
    write("backend.txt", "before\n");
    write("integration.sh", "#!/bin/sh\nexit 99\n");
    let session = f.session(true, true, true);
    let other = f.session(true, true, true);
    let started = Instant::now();
    let run = f.submit(
        &session,
        json!({"input":"parallel fixture","allow_helper_edits":true}),
    );
    let request = f.request();
    assert!(request.offers_edits());
    request.calls(vec![
        start("frontend", "front", &["frontend.txt"]),
        start("backend", "back", &["backend.txt"]),
        start("overlap", "front", &["integration.sh", "backend.txt"]),
        patch(
            "reserved",
            "frontend.txt",
            "before",
            "parent must not write",
        ),
        patch(
            "prepare-tests",
            "integration.sh",
            "exit 99",
            "set -eu\n[ \"$(cat frontend.txt)\" = frontend ]\n[ \"$(cat backend.txt)\" = backend ]",
        ),
    ]);
    let mut requests = [f.request(), f.request(), f.request()];
    requests.sort_by(|a, b| a.model().cmp(b.model()));
    let [back, front, parent] = requests;
    assert_eq!(
        [back.model(), front.model(), parent.model()],
        ["back", "front", "parent"]
    );
    for helper in [&back, &front] {
        let names: Vec<_> = helper.1["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["function"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["host_read", "host_list", "host_search", "host_patch"]
        );
    }
    let results = parent.1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["role"] == "tool")
        .map(|row| row["content"].as_str().unwrap())
        .collect::<Vec<_>>();
    let front_job = serde_json::from_str::<Value>(results[0]).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let back_job = serde_json::from_str::<Value>(results[1]).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(results[2].contains("active mutation or Helper reservation"));
    assert!(results[3].contains("active mutation or Helper reservation"));
    assert!(results[4].contains("patched file"));
    let live = format!("/sessions/{session}/runs/{run}/helpers/{front_job}");
    assert_eq!(f.get(&live, 'a').1["edits"][0]["last_outcome"], "not-run");
    assert_eq!(f.get(&live, 'b').0, 401);
    assert_eq!(
        f.get(
            &format!("/sessions/{other}/runs/{run}/helpers/{front_job}"),
            'a'
        )
        .0,
        404
    );

    let other_run = f.submit(
        &other,
        json!({"input":"independent session","allow_helper_edits":false}),
    );
    let other_request = f.request();
    assert!(!other_request.offers_edits());
    other_request.calls(vec![call(
        "cross-session",
        "host_write",
        json!({"path":"backend.txt","content":"do not write"}),
    )]);
    let other_done = f.request();
    assert!(
        other_done
            .last()
            .contains("active mutation or Helper reservation")
    );
    other_done.answer();
    f.drain(&other, &other_run, 1);

    front.calls(vec![
        call(
            "forged-write",
            "host_write",
            json!({"path":"frontend.txt","content":"do not write"}),
        ),
        call("forged-exec", "host_exec", json!({"argv":["/bin/false"]})),
        start("forged-nested", "back", &["backend.txt"]),
        patch("out-of-scope", "backend.txt", "before", "not mine"),
        patch("front", "frontend.txt", "before", "frontend"),
        patch("stale", "frontend.txt", "before", "must not apply"),
    ]);
    back.calls(vec![patch("back", "backend.txt", "before", "backend")]);
    let mut children = [f.request(), f.request()];
    children.sort_by(|a, b| a.model().cmp(b.model()));
    let [back_reply, front_reply] = children;
    let child_outcomes = front_reply.1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["role"] == "tool")
        .map(|row| row["content"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        child_outcomes
            .iter()
            .filter(|output| output.contains("unknown tool"))
            .count(),
        3
    );
    assert!(child_outcomes.contains(&"patch must target an active assigned file"));
    assert!(
        front_reply
            .last()
            .contains("patch did not match exactly once")
    );
    assert_eq!(back_reply.last(), "patched assigned file");
    let row = json!({"path":"frontend.txt","applied_patches":1,"last_outcome":"conflict"});
    assert_eq!(f.get(&live, 'a').1["edits"], json!([row]));
    front_reply.send(
        400,
        json!({"error":{"message":"fixture refused the final reply"}}),
    );
    back_reply.answer();
    parent.calls(vec![
        call(
            "collect-front",
            "delegate_await",
            json!({"job_id":front_job}),
        ),
        call("collect-back", "delegate_await", json!({"job_id":back_job})),
        call(
            "collect-twice",
            "delegate_await",
            json!({"job_id":front_job}),
        ),
        call(
            "test",
            "host_exec",
            json!({"argv":["/bin/sh","integration.sh"]}),
        ),
    ]);
    let after = f.request();
    let results = after.1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["role"] == "tool")
        .rev()
        .take(4)
        .map(|row| row["content"].as_str().unwrap())
        .collect::<Vec<_>>();
    let receipt: Value = serde_json::from_str(results[3]).unwrap();
    assert_eq!(receipt["edits"], json!([row]));
    assert_ne!(receipt["status"], "completed");
    assert_eq!(receipt["text"], "");
    assert_eq!(
        serde_json::from_str::<Value>(results[2]).unwrap()["edits"][0]["last_outcome"],
        "applied"
    );
    assert_eq!(
        serde_json::from_str::<Value>(results[1]).unwrap()["status"],
        "collected"
    );
    after.answer();
    let events = f.drain(&session, &run, 9);
    assert_eq!(events[8]["status"], "Succeeded", "{events:?}");
    assert_eq!(f.get(&live, 'a').1["edits"], receipt["edits"]);
    eprintln!(
        "scripted parallel workflow: {} ms",
        started.elapsed().as_millis()
    );
}

#[test]
fn writable_helper_cannot_launch_if_required_receipt_would_not_fit() {
    let f = Fixture::new(false, 185);
    let name = "a".repeat(100);
    std::fs::write(f.root.0.join(&name), "before").unwrap();
    let session = f.session(true, true, true);
    let run = f.submit(
        &session,
        json!({"input":"receipt budget","allow_helper_edits":true}),
    );
    f.request().calls(vec![start("bounded", "front", &[&name])]);
    let request = f.request();
    assert_eq!(request.model(), "parent");
    assert!(request.last().contains("output budget"));
    request.answer();
    f.drain(&session, &run, 1);
    assert_eq!(
        std::fs::read_to_string(f.root.0.join(name)).unwrap(),
        "before"
    );
}

#[test]
fn writable_helper_parent_stop_revokes_even_with_a_provider_still_running() {
    for cancel in [false, true] {
        let f = Fixture::new(false, 8192);
        let session = f.session(true, true, true);
        let run = f.submit(
            &session,
            json!({"input":"structured child","allow_helper_edits":true}),
        );
        f.request().calls(vec![start("editing", "front", &["a"])]);
        let first = f.request();
        let second = f.request();
        let (child, parent) = if first.model() == "front" {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(child.model(), "front");
        let reply = parent.tool_output("start");
        let job = reply["job_id"].as_str().unwrap();
        let path = format!("/sessions/{session}/runs/{run}/helpers/{job}");
        assert_eq!(f.get(&path, 'a').1["status"], "running");

        // Leave the child's provider response deliberately pending while the
        // parent completes. A pending provider carries no in-flight write.
        if cancel {
            let (status, body) =
                f.post(&format!("/sessions/{session}/runs/{run}/cancel"), json!({}));
            assert_eq!(status, 200, "{body}");
            drop(parent);
        } else {
            parent.answer();
        }
        f.drain(&session, &run, 1);
        let (_, preview) = f.get(&path, 'a');
        assert_eq!(preview["status"], "cancelled");
        assert_eq!(preview["edits"][0]["last_outcome"], "not-run");

        // The parent is terminal and a different run can write the file
        // without having to wait for the old provider socket.
        let other = f.session(true, true, true);
        let next = f.submit(&other, json!({"input":"direct edit after parent stopped"}));
        f.request().calls(vec![patch(
            "parent-patch",
            "a",
            "real-bytes-123",
            "parent owns this now",
        )]);
        f.request().answer();
        assert_eq!(f.drain(&other, &next, 1)[0]["status"], "Succeeded");
        assert_eq!(
            std::fs::read_to_string(f.root.0.join("a")).unwrap(),
            "parent owns this now"
        );
        drop(child);
    }
}

#[test]
fn writable_helper_queued_grant_is_not_admitted_after_provider_is_disabled() {
    let f = Fixture::new(false, 8192);
    let session = f.session(true, true, true);
    let runs = format!("/sessions/{session}/runs");
    let run = f.submit(&session, json!({"input":"in progress"}));
    let first = f.request();
    assert_eq!(f.post(&runs, json!({"input":"next","delivery":"queue","submission_id":"queued","allow_helper_edits":true})).0, 202);
    assert_eq!(
        f.post("/config/providers", json!({"id":"mock","enabled":false}))
            .0,
        200
    );
    first.answer();
    f.drain(&session, &run, 0);
    let (status, _) = f.post(
        &format!("/sessions/{session}/inbox/queued/start"),
        json!({}),
    );
    assert_eq!(status, 409);
    let (_, inbox) = f.get(&format!("/sessions/{session}/inbox"), 'a');
    assert_eq!(inbox["items"][0]["allow_helper_edits"], true);
    assert!(f.upstream.try_recv().is_err());
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn start_background_command(f: &Fixture, session: &str, script: &str) -> (String, String) {
    let run = f.submit(session, json!({"input": "background command"}));
    f.request().calls(vec![call(
        "background",
        "host_exec",
        json!({"background": true, "argv": ["/bin/sh", "-c", script]}),
    )]);
    let port = f.web.port;
    let receipt = thread::scope(|scope| {
        let drain = scope.spawn(|| {
            super::tools_real::observe_tools(port, session, &run, 1, |event| {
                if event["kind"] == "approval-required" {
                    let detail = &event["detail"];
                    let body = json!({"approval": detail["approval"], "call": detail["call"]});
                    assert_eq!(
                        post(
                            port,
                            &format!("/sessions/{session}/runs/{run}/approve"),
                            &body.to_string()
                        )
                        .0,
                        200
                    );
                }
            });
        });
        let next = f.request();
        let receipt = next.tool_output("host_exec");
        next.answer();
        drain.join().unwrap();
        receipt
    });
    assert_eq!(receipt["started"], true, "{receipt}");
    (
        receipt["task_id"].as_str().expect("task id").to_owned(),
        run,
    )
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn wait_task_output(
    f: &Fixture,
    session: &str,
    task_id: &str,
    stream: &str,
    expected: &str,
) -> Value {
    let path = format!("/sessions/{session}/tasks/{task_id}/output?stream={stream}&offset=0");
    let deadline = Instant::now() + WAIT;
    loop {
        let (status, page) = f.get(&path, 'a');
        assert_eq!(status, 200, "{page}");
        if page["text"].as_str() == Some(expected) {
            return page;
        }
        assert!(
            Instant::now() < deadline,
            "task output was not observed: {page}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
#[test]
fn task_views_list_output_stop_and_session_isolation() {
    let f = Fixture::new(false, 8192);
    let port = f.web.port;
    let (status, health) = f.get("/health", 'a');
    assert_eq!(status, 200);
    assert_eq!(health["task_views"], true, "{health}");

    for path in [
        "/sessions/missing/tasks",
        "/sessions/missing/tasks/t1/output?stream=stdout&offset=0",
    ] {
        assert_eq!(f.get(path, 'a').0, 404, "{path}");
    }
    assert_eq!(f.post("/sessions/missing/tasks/t1/stop", json!({})).0, 404);

    let session = f.session(true, false, false);
    let other = f.session(true, false, false);
    let (task, run) = start_background_command(
        &f,
        &session,
        "printf hello; printf err >&2; while [ ! -f release ]; do /bin/sleep 0.05; done; exit 7",
    );
    let (status, listed) = f.get(&format!("/sessions/{session}/tasks"), 'a');
    assert_eq!(status, 200, "{listed}");
    let tasks = listed["tasks"].as_array().expect("tasks array");
    assert_eq!(tasks.len(), 1, "{listed}");
    assert_eq!(tasks[0]["task_id"], task, "{listed}");
    assert_eq!(tasks[0]["run"], run, "{listed}");
    assert!(
        tasks[0]["call"]
            .as_str()
            .is_some_and(|call| !call.is_empty()),
        "{listed}"
    );
    assert_eq!(tasks[0]["status"], "running", "{listed}");

    let stdout = wait_task_output(&f, &session, &task, "stdout", "hello");
    assert_eq!(stdout["offset"], 0, "{stdout}");
    assert_eq!(stdout["next"], 5, "{stdout}");
    assert_eq!(stdout["end"], 5, "{stdout}");
    assert_eq!(stdout["discarded"], 0, "{stdout}");
    assert_eq!(stdout["truncated"], false, "{stdout}");
    let (status, next_page) = f.get(
        &format!("/sessions/{session}/tasks/{task}/output?stream=stdout&offset=5"),
        'a',
    );
    assert_eq!(status, 200, "{next_page}");
    assert_eq!(next_page["offset"], 5, "{next_page}");
    assert_eq!(next_page["next"], 5, "{next_page}");
    assert_eq!(next_page["text"], "", "{next_page}");
    let stderr = wait_task_output(&f, &session, &task, "stderr", "err");
    assert_eq!(stderr["end"], 3, "{stderr}");
    for path in [
        format!("/sessions/{session}/tasks/{task}/output?stream=other&offset=0"),
        format!("/sessions/{session}/tasks/{task}/output?stream=stdout&offset=bad"),
        format!("/sessions/{session}/tasks/{task}/output?stream=stdout&offset=99"),
    ] {
        assert_eq!(f.get(&path, 'a').0, 400, "{path}");
    }

    let (status, foreign) = f.get(&format!("/sessions/{other}/tasks"), 'a');
    assert_eq!(status, 200, "{foreign}");
    assert_eq!(foreign["tasks"], json!([]), "{foreign}");
    assert_eq!(
        f.get(
            &format!("/sessions/{other}/tasks/{task}/output?stream=stdout&offset=0"),
            'a'
        )
        .0,
        404
    );
    assert_eq!(
        f.post(&format!("/sessions/{other}/tasks/{task}/stop"), json!({}))
            .0,
        404
    );
    assert_eq!(
        f.get(
            &format!("/sessions/{session}/tasks/tdead/output?stream=stdout&offset=0"),
            'a'
        )
        .0,
        404
    );
    assert_eq!(
        f.post(&format!("/sessions/{session}/tasks/tdead/stop"), json!({}))
            .0,
        404
    );
    let (status, still_running) = f.get(&format!("/sessions/{session}/tasks"), 'a');
    assert_eq!(status, 200, "{still_running}");
    assert_eq!(still_running["tasks"][0]["status"], "running");

    let (status, _) = round_trip(
        port,
        &format!("GET /sessions/{session}/tasks HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n\r\n"),
    );
    assert_eq!(status, 401);
    assert_eq!(
        f.post(
            &format!("/sessions/{session}/tasks/{task}/stop"),
            json!({"force": true})
        )
        .0,
        400
    );
    let (status, stopped) = f.post(&format!("/sessions/{session}/tasks/{task}/stop"), json!({}));
    assert_eq!(status, 200, "{stopped}");
    assert_eq!(stopped["task_id"], task, "{stopped}");
    assert!(
        matches!(
            stopped["status"].as_str(),
            Some("stopping" | "cleanup_pending" | "cancelled")
        ),
        "{stopped}"
    );
    let deadline = Instant::now() + WAIT;
    let terminal = loop {
        let (status, listed) = f.get(&format!("/sessions/{session}/tasks"), 'a');
        assert_eq!(status, 200, "{listed}");
        let job = listed["tasks"][0].clone();
        if matches!(
            job["status"].as_str(),
            Some("exited" | "signalled" | "timed_out" | "cancelled" | "cleanup_failed")
        ) {
            break job;
        }
        assert!(Instant::now() < deadline, "task did not stop: {listed}");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(terminal["task_id"], task, "{terminal}");
    assert_eq!(terminal["status"], "cancelled", "{terminal}");
    assert_eq!(terminal["exit_code"], Value::Null, "{terminal}");
    let (status, repeated) = f.post(&format!("/sessions/{session}/tasks/{task}/stop"), json!({}));
    assert_eq!(status, 200, "{repeated}");
    assert_eq!(repeated, terminal);
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_views_reject_strict_and_restored_sessions() {
    let strict = Fixture::new(true, 8192);
    let strict_session = strict.session(false, false, false);
    let (status, _) = strict.get(&format!("/sessions/{strict_session}/tasks"), 'a');
    assert_eq!(status, 403);
    assert_eq!(
        strict
            .get(
                &format!("/sessions/{strict_session}/tasks/t1/output?stream=stdout&offset=0"),
                'a'
            )
            .0,
        403
    );
    assert_eq!(
        strict
            .post(
                &format!("/sessions/{strict_session}/tasks/t1/stop"),
                json!({})
            )
            .0,
        403
    );

    use nxa_core::{STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore};
    use std::os::unix::fs::PermissionsExt;

    let root = FixtureRoot::new();
    let private = FixtureRoot::new();
    let store_dir = private.0.join("store");
    std::fs::create_dir(&store_dir).unwrap();
    std::fs::set_permissions(&store_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut store = nxa_session::FileSessionStore::open(&store_dir).unwrap();
    store
        .initialize_session(
            &SessionCheckpoint::new(
                SessionId::new("restored-taskless").unwrap(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                "web-test",
            )
            .unwrap(),
        )
        .unwrap();
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new(
                "mock",
                "Mock",
                AdapterKind::Direct,
                Some("http://127.0.0.1:1/v1".to_owned()),
                CredentialRef::env_var("HOME").unwrap(),
                "m",
            )
            .unwrap(),
        )
        .unwrap();
    config
        .add_model(ModelEntry::new("m", "mock", "m").unwrap())
        .unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server.set_config(config, Some(private.0.join("config.json")));
    server
        .set_tools_mode(ToolsMode::Development {
            root: root.0.clone(),
        })
        .unwrap();
    server.set_auth_token(&"a".repeat(64)).unwrap();
    server.set_session_store(nxa_runtime::SessionStoreHandle::new(Box::new(store)));
    let server = Arc::new(server);
    let listener = Listener::start(move |socket| server.handle_connection(socket));
    let restored_path = "/sessions/restored-taskless/restore";
    let (status, restored) = post(
        listener.port,
        restored_path,
        r#"{"provider":"mock","model":"m"}"#,
    );
    assert_eq!(status, 200, "{restored}");
    assert_eq!(restored["session"], "restored-taskless");
    assert_eq!(restored["restored"], true);
    let get = |path: &str| {
        round_trip(
            listener.port,
            &format!(
                "GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{}\r\nauthorization: Bearer {}\r\n\r\n",
                listener.port,
                "a".repeat(64)
            ),
        )
    };
    assert_eq!(get("/sessions/restored-taskless/tasks").0, 403);
    assert_eq!(
        get("/sessions/restored-taskless/tasks/t1/output?stream=stdout&offset=0").0,
        403
    );
    assert_eq!(
        post(
            listener.port,
            "/sessions/restored-taskless/tasks/t1/stop",
            "{}"
        )
        .0,
        403
    );
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_view_polling_does_not_extend_idle_session_life() {
    let f = Fixture::new_with_idle(false, 8192, 1);
    let session = f.session(true, false, false);
    let path = format!("/sessions/{session}/tasks");
    thread::sleep(Duration::from_millis(1100));
    let (status, listed) = f.get(&path, 'a');
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["tasks"], json!([]), "{listed}");
    f.server.cleanup_idle_sessions();
    let (status, after) = f.get(&path, 'a');
    assert_eq!(
        status, 404,
        "task polling kept an idle session alive: {after}"
    );
}
