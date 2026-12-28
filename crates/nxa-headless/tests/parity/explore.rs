//! Real-loopback Explore parity with explicit Helper collection.
//!
//! Server development sessions expose Edit, `files` and automatic delivery on
//! `delegate_start`; stdio keeps explicit collection only. Those intentional
//! schema differences are asserted separately rather than normalized away.

use super::{
    EventStream, TempDir, bin, child_create_session, child_options, child_snapshot_json,
    child_submit, http_request, next_child_event, serve,
};
use nxa_wire::{Op, StdioClient, encode_run_event};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const PARENT_MODEL: &str = "parent-model";
const CHILD_MODEL: &str = "child-model";
const PARENT_INPUT: &str = "parent transcript";
const CHILD_TASK: &str = "read fixture file";
const CHILD_ANSWER: &str = "fixture confirmed";
const FIXTURE_FILE: &str = "real-bytes-123";

#[derive(Clone, Default)]
struct FixtureState {
    parent_tools: Value,
    child_tools: Value,
    parent_turns: u32,
    child_turns: u32,
    delivery_property: bool,
    used_delivery: bool,
    child_contains_parent_input: bool,
    child_task_ok: bool,
    child_read_ok: bool,
    errors: Vec<String>,
}

fn provider_fixture() -> (String, Arc<Mutex<FixtureState>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("fixture binds");
    let endpoint = format!("http://{}/v1", listener.local_addr().expect("fixture addr"));
    let state = Arc::new(Mutex::new(FixtureState::default()));
    let worker_state = Arc::clone(&state);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            stream.set_nonblocking(false).expect("fixture blocking");
            let request = read_chat_request(&mut stream);
            let body = script_request(&worker_state, &request);
            write_chat_response(&mut stream, &body);
        }
    });
    (endpoint, state)
}

fn read_chat_request(stream: &mut TcpStream) -> Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("fixture timeout");
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).expect("request head");
        head.push(byte[0]);
        assert!(head.len() < 16_384, "request head bounded");
    }
    let head = String::from_utf8(head).expect("request head UTF-8");
    assert!(
        head.starts_with("POST /v1/chat/completions HTTP/1.1"),
        "{head}"
    );
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length: ")
                .map(|value| value.trim().parse::<usize>().expect("length parses"))
        })
        .expect("content length");
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).expect("request body");
    serde_json::from_slice(&body).expect("request JSON")
}

fn write_chat_response(stream: &mut TcpStream, body: &str) {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    for chunk in body.as_bytes().chunks(17) {
        if stream
            .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
            .is_err()
            || stream.write_all(chunk).is_err()
            || stream.write_all(b"\r\n").is_err()
        {
            return;
        }
    }
    let _ = stream.write_all(b"0\r\n\r\n");
    let _ = stream.flush();
}

fn sse(input: u64, output: u64, chunks: &[Value]) -> String {
    let usage =
        json!({"choices": [], "usage": {"prompt_tokens": input, "completion_tokens": output}});
    let mut body = chunks
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect::<String>();
    body.push_str(&format!("data: {usage}\n\ndata: [DONE]\n\n"));
    body
}

fn text_sse(text: &str, input: u64, output: u64) -> String {
    sse(
        input,
        output,
        &[json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": "stop"}]})],
    )
}

fn tool_call_sse(call: &str, name: &str, arguments: &Value, input: u64, output: u64) -> String {
    sse(
        input,
        output,
        &[
            json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                {"index": 0, "id": call, "type": "function",
                 "function": {"name": name, "arguments": arguments.to_string()}}
            ]}, "finish_reason": null}]}),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
        ],
    )
}

fn tool_visibility(request: &Value) -> Value {
    let mut tools = request["tools"].as_array().cloned().unwrap_or_default();
    tools.sort_by(|left, right| {
        left["function"]["name"]
            .as_str()
            .cmp(&right["function"]["name"].as_str())
    });
    Value::Array(tools)
}

fn find_tool<'a>(tools: &'a [Value], name: &str) -> Option<&'a Value> {
    tools
        .iter()
        .find(|tool| tool["function"]["name"].as_str() == Some(name))
}

fn script_request(state: &Arc<Mutex<FixtureState>>, request: &Value) -> String {
    match request["model"].as_str().unwrap_or_default() {
        CHILD_MODEL => script_child(state, request),
        PARENT_MODEL => script_parent(state, request),
        other => {
            state
                .lock()
                .expect("fixture state")
                .errors
                .push(format!("unexpected model {other}"));
            text_sse("unexpected model", 0, 0)
        }
    }
}

fn script_parent(state: &Arc<Mutex<FixtureState>>, request: &Value) -> String {
    let tools = tool_visibility(request);
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    let last_content = messages
        .last()
        .and_then(|message| message["content"].as_str())
        .unwrap_or_default();
    let mut guard = state.lock().expect("fixture state");
    if guard.parent_tools.is_null() {
        guard.parent_tools = tools.clone();
    }
    guard.parent_turns += 1;
    let response = match guard.parent_turns {
        1 => {
            let delivery = find_tool(tools.as_array().expect("tools"), "delegate_start")
                .is_some_and(|tool| {
                    tool["function"]["parameters"]["properties"]
                        .get("delivery")
                        .is_some()
                });
            guard.delivery_property = delivery;
            guard.used_delivery = delivery;
            let mut arguments = json!({"role": "explore", "task": CHILD_TASK, "model": "model-b"});
            // Server defaults capable Explore to steer; ask for explicit await.
            if delivery {
                arguments["delivery"] = json!("await");
            }
            tool_call_sse("parent-start", "delegate_start", &arguments, 101, 11)
        }
        2 | 3 => {
            let result: Value = serde_json::from_str(last_content).unwrap_or(Value::Null);
            let job = result["job_id"].as_str().unwrap_or("missing-job");
            let (id, input, output) = if guard.parent_turns == 2 {
                ("parent-await", 202, 22)
            } else {
                ("parent-await-again", 303, 33)
            };
            tool_call_sse(id, "delegate_await", &json!({"job_id": job}), input, output)
        }
        4 => text_sse("parent collected result", 404, 44),
        other => {
            guard.errors.push(format!("unexpected parent turn {other}"));
            text_sse("unexpected parent turn", 0, 0)
        }
    };
    drop(guard);
    response
}

fn script_child(state: &Arc<Mutex<FixtureState>>, request: &Value) -> String {
    let tools = tool_visibility(request);
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    let last = messages.last().cloned().unwrap_or(Value::Null);
    let task = messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .and_then(|message| message["content"].as_str())
        .unwrap_or_default();
    let mut guard = state.lock().expect("fixture state");
    if guard.child_tools.is_null() {
        guard.child_tools = tools;
    } else if guard.child_tools != tools {
        guard.errors.push("child tools changed".to_owned());
    }
    if messages.iter().any(|message| {
        message["content"]
            .as_str()
            .is_some_and(|content| content.contains(PARENT_INPUT))
    }) {
        guard.child_contains_parent_input = true;
    }
    guard.child_turns += 1;
    let response = match guard.child_turns {
        1 => {
            guard.child_task_ok = last["role"] == "user" && task == CHILD_TASK;
            tool_call_sse("child-read", "host_read", &json!({"path": "a"}), 1001, 10)
        }
        2 => {
            guard.child_read_ok = last["role"] == "tool" && last["content"] == FIXTURE_FILE;
            text_sse(CHILD_ANSWER, 1002, 20)
        }
        other => {
            guard.errors.push(format!("unexpected child turn {other}"));
            text_sse("unexpected child turn", 0, 0)
        }
    };
    drop(guard);
    response
}

fn prepare_workspace(root: &TempDir) -> PathBuf {
    let workspace = root.path.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace creates");
    std::fs::write(workspace.join("a"), FIXTURE_FILE).expect("fixture file writes");
    workspace
}

fn write_config(root: &TempDir, endpoint: &str) -> PathBuf {
    let path = root.path.join("config.json");
    let document = json!({
        "revision": 2,
        "providers": [{
            "id": "mock", "display_name": "Loopback Fixture", "adapter": "direct",
            "protocol": "chat_completions", "endpoint": endpoint,
            "credential": {"stored": "mock"}, "default_model": PARENT_MODEL
        }],
        "models": [
            {"id": "model-a", "provider": "mock", "name": PARENT_MODEL},
            {"id": "model-b", "provider": "mock", "name": CHILD_MODEL}
        ],
        "favourites": [], "recent": []
    });
    std::fs::write(&path, document.to_string()).expect("config writes");
    nxa_config::store_stored_credential_at(
        &path.with_file_name("credentials.json"),
        "mock",
        "fixture-token",
    )
    .expect("credential stores");
    path
}

fn common_delegate_start(tools: &[Value]) -> Value {
    let schema = find_tool(tools, "delegate_start")
        .map(|tool| tool["function"]["parameters"].clone())
        .unwrap_or(Value::Null);
    json!({
        "properties": {
            "role": schema["properties"]["role"],
            "task": schema["properties"]["task"],
            "model": schema["properties"]["model"],
            "thinking": schema["properties"]["thinking"],
        },
        "required": schema["required"],
    })
}

fn normalize(
    events: &[Value],
    fixture: &FixtureState,
    submit_reply: &str,
    snapshot: &Value,
) -> Value {
    let mut event_types: Vec<String> = Vec::new();
    let mut turn_text = Vec::<String>::new();
    let mut current_turn = None;
    let mut provisional = Vec::new();
    let (mut effects, mut parent_final, mut await_jobs) = (Vec::new(), Vec::new(), Vec::new());
    let mut call_tools: Vec<(String, String)> = Vec::new();
    let (mut start_job, mut start_call_is_job) = (String::new(), false);
    let (mut completed_text, mut child_usage) = (Value::Null, Value::Null);
    let (mut started, mut completed, mut collected) = (0u32, 0u32, 0u32);
    let (mut child_completion_events, mut terminal_count) = (0u32, 0u32);
    let mut terminal_outcome = Value::Null;
    for event in events {
        let kind = event["kind"].as_str().unwrap_or_default();
        let payload = &event["payload"];
        // Provisional counters may race model-request-finished. Compare their
        // values in arrival order, keeping final usage in the lifecycle trace.
        if kind == "usage" && payload["finality"] == "Provisional" {
            provisional.push(json!([payload["input"], payload["output"]]));
            continue;
        }
        // Text can stream provisionally or arrive in the validated final
        // batch. Compare exact bytes per model turn, not the flush timing.
        if kind == "model-request-started" {
            current_turn = Some(payload["turn"].as_str().expect("model turn"));
            turn_text.push(String::new());
        } else if kind == "assistant-text" {
            assert_eq!(
                payload["turn"].as_str(),
                Some(current_turn.expect("active turn"))
            );
            turn_text
                .last_mut()
                .expect("model turn")
                .push_str(payload["text"].as_str().expect("text"));
            continue;
        } else if kind == "usage" && payload["finality"] == "Final" {
            current_turn = None;
        }
        event_types.push(kind.to_owned());
        match kind {
            "child-completion" => child_completion_events += 1,
            "tool-started" => call_tools.push((
                payload["call"].as_str().unwrap_or_default().to_owned(),
                payload["tool"].as_str().unwrap_or_default().to_owned(),
            )),
            "tool-finished" => {
                let call = payload["call"].as_str().unwrap_or_default();
                let tool = call_tools
                    .iter()
                    .rev()
                    .find(|(candidate, _)| candidate.as_str() == call)
                    .map(|(_, tool)| tool.as_str())
                    .unwrap_or("unknown");
                let outcome = &payload["outcome"];
                let parsed: Value =
                    serde_json::from_str(outcome["content"].as_str().unwrap_or_default())
                        .unwrap_or(Value::Null);
                let mut result = json!({
                    "status": outcome["status"], "effect": outcome["effect"],
                    "evidence": outcome["evidence"], "truncated": outcome["truncated"],
                });
                match tool {
                    "delegate_start" => {
                        let status = parsed["status"].as_str().unwrap_or_default();
                        let job = parsed["job_id"].as_str().unwrap_or_default();
                        start_call_is_job = !job.is_empty() && job == call;
                        started += u32::from(status == "accepted");
                        start_job = job.to_owned();
                        result["content"] = json!({"status": status});
                    }
                    "delegate_await" => {
                        let status = parsed["status"].as_str().unwrap_or_default();
                        let job = parsed["job_id"].as_str().unwrap_or_default();
                        await_jobs.push(!job.is_empty() && job == start_job.as_str());
                        if status == "completed" {
                            completed += 1;
                            completed_text = parsed["text"].clone();
                            child_usage = json!([parsed["input_tokens"], parsed["output_tokens"]]);
                        } else if status == "collected" {
                            collected += 1;
                        }
                        result["content"] = json!({
                            "status": status, "text": parsed.get("text"),
                            "truncated": parsed.get("truncated"),
                            "input_tokens": parsed.get("input_tokens"),
                            "output_tokens": parsed.get("output_tokens"),
                        });
                    }
                    other => {
                        result["content"] = json!({"tool": other, "content": outcome["content"]})
                    }
                }
                effects.push(json!({"tool": tool, "outcome": result}));
            }
            "usage" if payload["finality"].as_str() == Some("Final") => {
                parent_final.push(json!({"input": payload["input"], "output": payload["output"]}));
            }
            "run-finished" => {
                terminal_count += 1;
                terminal_outcome = payload["outcome"].clone();
            }
            _ => {}
        }
    }
    let parent_tools = fixture.parent_tools.as_array().cloned().unwrap_or_default();
    let common_parent = parent_tools
        .iter()
        .filter(|tool| tool["function"]["name"] != "delegate_start")
        .cloned()
        .collect::<Vec<_>>();
    let snapshot_outcomes = snapshot["known_outcomes"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    json!({"status": item["status"], "effect": item["effect"],
                           "evidence": item["evidence"]})
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({
        "submit_reply": submit_reply,
        "tool_visibility": {
            "common_parent_tools": common_parent,
            "delegate_start_common": common_delegate_start(&parent_tools),
            "child_tools": fixture.child_tools.clone(),
        },
        "event_types": event_types,
        "turn_text": turn_text,
        "provisional_usage": provisional,
        "effects": effects,
        "child_origin": {
            "start_call_is_job": start_call_is_job,
            "await_jobs_match_start": await_jobs,
            "result_text": completed_text,
            "child_result_usage": child_usage.clone(),
            "child_completion_events": child_completion_events,
            "child_requests": fixture.child_turns,
            "child_task_ok": fixture.child_task_ok,
            "child_read_ok": fixture.child_read_ok,
            "child_contains_parent_input": fixture.child_contains_parent_input,
        },
        "claims": {"claim_count": completed, "started_jobs": started,
                   "collected_attempts": collected},
        "usage": {"parent_final": parent_final, "child_result": child_usage},
        "terminal": {
            "outcome": terminal_outcome, "count": terminal_count,
            "is_last": events.last().is_some_and(|event| event["kind"] == "run-finished"),
        },
        "snapshot": {"lifecycle": snapshot["lifecycle"], "outcome": snapshot["outcome"],
                     "outcomes": snapshot_outcomes},
    })
}

fn run_http() -> (Value, FixtureState) {
    let root = TempDir::new("explore-http");
    let workspace = prepare_workspace(&root);
    let (endpoint, state) = provider_fixture();
    let config_path = write_config(&root, &endpoint);
    let config = nxa_config::load(&config_path)
        .expect("config loads")
        .expect("config exists");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("executor builds");
    let mut server = nxa_server::Server::new(runtime.handle().clone());
    server.set_config(config, Some(config_path));
    server
        .set_server_settings(&nxa_config::ServerSettings {
            exploration_models: vec!["model-b".into()],
            ..Default::default()
        })
        .expect("exploration settings");
    server
        .set_tools_settings(&nxa_config::ToolsSettings {
            network_access: false,
            ..Default::default()
        })
        .expect("tools settings");
    server
        .set_tools_mode(nxa_server::ToolsMode::Development { root: workspace })
        .expect("tools mode");
    let token = "a".repeat(64);
    server.set_auth_token(&token).expect("auth token");
    let port = serve(server, runtime);
    let session_body = json!({
        "provider": "mock", "model": "model-a", "project": "default", "delegation": true
    });
    let (status, reply) = http_request(
        port,
        Some(token.as_str()),
        "POST",
        "/sessions",
        Some(&session_body),
    );
    assert_eq!(status, 201, "{reply}");
    assert_eq!(reply["delegation"], true, "{reply}");
    assert_eq!(reply["writable_helpers"], true, "{reply}");
    let session = reply["session"].as_str().expect("session id").to_owned();
    let run_body = json!({"input": PARENT_INPUT, "profile": "parity-test"});
    let (status, reply) = http_request(
        port,
        Some(token.as_str()),
        "POST",
        &format!("/sessions/{session}/runs"),
        Some(&run_body),
    );
    assert_eq!(status, 201, "{reply}");
    let submit_reply = reply["reply"].as_str().expect("reply").to_owned();
    let run = reply["run"].as_str().expect("run").to_owned();
    let mut stream = EventStream::attach_with_auth(port, &session, &run, Some(token.as_str()));
    let mut events = Vec::new();
    let mut last_seq = None;
    loop {
        let event = stream.next();
        let seq = event["seq"].as_u64().expect("HTTP sequence");
        assert!(last_seq.is_none_or(|previous| seq > previous));
        last_seq = Some(seq);
        let kind = event["kind"].as_str().expect("event kind").to_owned();
        let terminal = kind == "run-finished";
        events.push(json!({"kind": kind, "payload": event["detail"]}));
        if terminal {
            break;
        }
    }
    let snapshot_path = format!("/sessions/{session}/snapshot?run={run}");
    let (status, snapshot) = http_request(port, Some(token.as_str()), "GET", &snapshot_path, None);
    assert_eq!(status, 200, "{snapshot}");
    let record = state.lock().expect("fixture state").clone();
    assert!(
        record.errors.is_empty(),
        "fixture errors: {:?}",
        record.errors
    );
    (
        normalize(&events, &record, &submit_reply, &snapshot),
        record,
    )
}

fn run_stdio(task_views: bool) -> (Value, FixtureState) {
    let root = TempDir::new("explore-stdio");
    let workspace = prepare_workspace(&root);
    let (endpoint, state) = provider_fixture();
    let config = write_config(&root, &endpoint);
    let base = root.path.join("base.json");
    std::fs::write(
        &base,
        json!({"revision": 1, "defaults": {"server": {"exploration_models": ["model-b"]}}})
            .to_string(),
    )
    .expect("base config writes");
    let args = [
        OsString::from("--stdio"),
        OsString::from("--config"),
        config.into_os_string(),
        OsString::from("--base-config"),
        base.into_os_string(),
        OsString::from("--tools-root"),
        workspace.into_os_string(),
        OsString::from("--network"),
        OsString::from("disabled"),
    ];
    let (client, ready) = StdioClient::spawn_with_options(&bin(), &args, child_options(&root))
        .expect("stdio child starts");
    let op = if task_views {
        assert!(
            ready.supports("task-views-v1"),
            "stdio child lacks task views: {:?}",
            ready.capabilities
        );
        Op::TaskSessionCreate {
            model: Some("model-a".into()),
            project_root: None,
            helpers: true,
        }
    } else {
        Op::SessionCreate {
            model: Some("model-a".into()),
            project_root: None,
            helpers: true,
        }
    };
    let (session, created) = child_create_session(&client, op);
    if task_views {
        assert_eq!(created["task_views"], true, "{created}");
    }
    assert_eq!(created["helpers"], true, "{created}");
    assert_eq!(created["writable"], true, "{created}");
    let mut receiver = client.register_session(session.clone());
    let (submit_reply, run) = child_submit(&client, &session, PARENT_INPUT);
    let mut events = Vec::new();
    let mut last_seq = None;
    loop {
        let event = next_child_event(&mut receiver);
        let value = encode_run_event(&event);
        let seq = value["seq"].as_u64().expect("event seq");
        assert!(last_seq.is_none_or(|previous| seq > previous));
        last_seq = Some(seq);
        let payload = value["payload"].clone();
        let kind = payload["type"].as_str().expect("event type").to_owned();
        let terminal = kind == "run-finished";
        events.push(json!({"kind": kind, "payload": payload}));
        if terminal {
            break;
        }
    }
    let snapshot = child_snapshot_json(&client, &run);
    client.shutdown(Duration::from_secs(5));
    let record = state.lock().expect("fixture state").clone();
    assert!(
        record.errors.is_empty(),
        "fixture errors: {:?}",
        record.errors
    );
    (
        normalize(&events, &record, &submit_reply, &snapshot),
        record,
    )
}

#[test]
fn real_loopback_explore_explicit_collection_matches_across_transports() {
    // Authenticated Server reads the operator's global plugin catalog even
    // with an explicit config file. Isolate HOME without mutating other tests.
    if std::env::var_os("NXA_TEST_EXPLORE_HOME").is_none() {
        let home = TempDir::new("explore-home");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "explore::real_loopback_explore_explicit_collection_matches_across_transports",
            ])
            .env("HOME", &home.path)
            .env("XDG_CONFIG_HOME", &home.path)
            .env("NXA_TEST_EXPLORE_HOME", &home.path)
            .env_remove("NXA_CONFIG")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let (http, http_fixture) = run_http();
    // Authenticated development sessions expose the task tool on HTTP, while
    // stdio only installs the same tools for an explicit task-view session.
    let parent_tools = http["tool_visibility"]["common_parent_tools"]
        .as_array()
        .expect("parent tools");
    let (child, child_fixture) = run_stdio(find_tool(parent_tools, "task").is_some());
    assert_eq!(child, http, "HTTP and stdio Explore runs differ");
    let common = &http;
    assert_eq!(common["submit_reply"], "accepted");
    assert_eq!(
        common["turn_text"],
        json!(["", "", "", "parent collected result"])
    );
    assert_eq!(
        common["tool_visibility"]["delegate_start_common"],
        json!({
            "properties": {
                "role": {"type": "string"}, "task": {"type": "string"},
                "model": {"type": "string"}, "thinking": {"type": "string"},
            },
            "required": ["role", "task"],
        })
    );
    let child_tools = common["tool_visibility"]["child_tools"]
        .as_array()
        .expect("child tools")
        .iter()
        .map(|tool| tool["function"]["name"].as_str().expect("child tool name"))
        .collect::<Vec<_>>();
    assert_eq!(child_tools, vec!["host_list", "host_read", "host_search"]);
    assert!(
        parent_tools
            .iter()
            .any(|tool| tool["function"]["name"] == "delegate_await")
    );
    assert!(
        parent_tools
            .iter()
            .all(|tool| tool["function"]["name"] != "delegate_start")
    );
    assert_eq!(
        common["effects"],
        json!([
            {"tool": "delegate_start", "outcome": {
                "status": "Succeeded", "effect": "KnownNotApplied",
                "evidence": "HostObserved", "truncated": false,
                "content": {"status": "accepted"}}},
            {"tool": "delegate_await", "outcome": {
                "status": "Succeeded", "effect": "KnownNotApplied",
                "evidence": "HostObserved", "truncated": false,
                "content": {"status": "completed", "text": CHILD_ANSWER,
                    "truncated": false, "input_tokens": 1002, "output_tokens": 20}}},
            {"tool": "delegate_await", "outcome": {
                "status": "Succeeded", "effect": "KnownNotApplied",
                "evidence": "HostObserved", "truncated": false,
                "content": {"status": "collected", "text": null, "truncated": null,
                    "input_tokens": null, "output_tokens": null}}},
        ])
    );
    assert_eq!(
        common["child_origin"],
        json!({
            "start_call_is_job": true,
            "await_jobs_match_start": [true, true],
            "result_text": CHILD_ANSWER,
            "child_result_usage": [1002, 20],
            "child_completion_events": 0,
            "child_requests": 2,
            "child_task_ok": true,
            "child_read_ok": true,
            "child_contains_parent_input": false,
        })
    );
    assert_eq!(
        common["claims"],
        json!({"claim_count": 1, "started_jobs": 1, "collected_attempts": 1})
    );
    assert_eq!(
        common["usage"],
        json!({
            "parent_final": [
                {"input": 101, "output": 11}, {"input": 202, "output": 22},
                {"input": 303, "output": 33}, {"input": 404, "output": 44},
            ],
            "child_result": [1002, 20],
        })
    );
    assert_eq!(
        common["terminal"],
        json!({"outcome": "completed", "count": 1, "is_last": true})
    );
    assert_eq!(common["snapshot"]["lifecycle"], "finalized");
    assert_eq!(common["snapshot"]["outcome"], "completed");
    let outcomes = common["snapshot"]["outcomes"].as_array().expect("outcomes");
    assert_eq!(outcomes.len(), 3);
    assert!(outcomes.iter().all(|outcome| {
        outcome["status"] == "Succeeded"
            && outcome["effect"] == "KnownNotApplied"
            && outcome["evidence"] == "HostObserved"
    }));
    assert_eq!(http_fixture.parent_turns, 4);
    assert_eq!(http_fixture.child_turns, 2);
    assert_eq!(child_fixture.parent_turns, 4);
    assert_eq!(child_fixture.child_turns, 2);

    let http_start = find_tool(
        http_fixture.parent_tools.as_array().expect("parent tools"),
        "delegate_start",
    )
    .expect("server delegate_start");
    let child_start = find_tool(
        child_fixture.parent_tools.as_array().expect("parent tools"),
        "delegate_start",
    )
    .expect("stdio delegate_start");
    let http_properties = http_start["function"]["parameters"]["properties"]
        .as_object()
        .expect("server properties");
    let child_properties = child_start["function"]["parameters"]["properties"]
        .as_object()
        .expect("stdio properties");
    assert_eq!(http_properties.len(), 6);
    assert!(http_properties.contains_key("files") && http_properties.contains_key("delivery"));
    assert_eq!(child_properties.len(), 4);
    assert!(!child_properties.contains_key("files") && !child_properties.contains_key("delivery"));
    let http_description = http_start["function"]["description"]
        .as_str()
        .expect("server description");
    let child_description = child_start["function"]["description"]
        .as_str()
        .expect("stdio description");
    assert!(http_description.to_ascii_lowercase().contains("edit"));
    assert!(http_description.contains("Set delivery to await"));
    assert!(!child_description.to_ascii_lowercase().contains("edit"));
    assert!(!child_description.contains("delivery"));
    assert!(http_fixture.delivery_property && http_fixture.used_delivery);
    assert!(!child_fixture.delivery_property && !child_fixture.used_delivery);
}
