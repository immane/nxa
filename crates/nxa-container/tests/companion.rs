//! Offline companion tests use isolated child processes and a fake peer.

use nxa_config::ToolsSettings;
use nxa_container::{ContainerError, resolve_local_image, tool_registrations_with_settings};
use nxa_core::{
    ApprovedScope, CallId, CancellationToken, EffectState, Evidence, ExecutionStatus, M0_REVISION,
    NormalizedArgs, RunId, ToolCall, ToolContext, ToolId, ToolOutcome, ToolPort, ToolRegistration,
    TurnId,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

type Port = Arc<dyn ToolPort + Send + Sync>;
const CHILD: &str = "companion::child_case";
fn unavailable() -> ContainerError {
    ContainerError::WorkloadPreparation(
        "container backend missing, incompatible or unavailable; check NXA_CONTAINER_BACKEND",
    )
}
fn image(hex: char) -> String {
    format!("sha256:{}", hex.to_string().repeat(64))
}
fn settings() -> ToolsSettings {
    ToolsSettings {
        network_access: false,
        ..ToolsSettings::default()
    }
}

struct Fixture {
    root: PathBuf,
    workspace: PathBuf,
    log: PathBuf,
    marker: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = fs::canonicalize("/tmp").unwrap();
        let root = base.join(format!(
            "nxa-companion-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        fs::create_dir(root.join("home")).unwrap();
        Self {
            log: root.join("log"),
            marker: root.join("marker"),
            workspace: fs::canonicalize(workspace).unwrap(),
            root,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn install(fx: &Fixture, scenario: &str) -> PathBuf {
    let path = fx.root.join("backend");
    fs::write(&path, fake_script(fx, scenario)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    fs::canonicalize(path).unwrap()
}

fn fake_script(fx: &Fixture, scenario: &str) -> String {
    let (log, marker, resolved) = (
        fx.log.to_str().unwrap(),
        fx.marker.to_str().unwrap(),
        image('c'),
    );
    format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time
SCENARIO, LOG, MARKER, IMAGE = {scenario:?}, {log:?}, {marker:?}, {resolved:?}
if "TEST_PROVIDER_KEY" in os.environ:
    sys.exit("provider key leaked to backend")

def note(v):
    with open(LOG, "a") as f:
        f.write(json.dumps(v) + "\n")

def send(reply):
    print(json.dumps([rid, reply]), flush=True)

def outcome(status, effect, content="fixture"):
    send({{"outcome": {{"status": status, "effect": effect, "evidence": "plugin-reported",
          "content": content, "truncated": False, "unavailable": False}}}})

for raw in sys.stdin:
    rid, req = json.loads(raw)
    note({{"id": rid, "request": req}})
    kind = next(iter(req))
    if kind == "hello":
        if SCENARIO == "slow":
            time.sleep(10)
        send({{"ready": {{
            "version": 2 if SCENARIO == "bad_version" else 1,
            "capability": "other" if SCENARIO == "bad_capability" else "container.lifecycle-v1"
        }}}})
    elif kind == "resolve":
        if SCENARIO == "resolve_stale_reply":
            rid += 1
        if SCENARIO == "resolve_refused":
            send("refused")
        elif SCENARIO == "resolve_malformed":
            print("not-json", flush=True)
        else:
            send({{"resolved": {{"image": "stale" if SCENARIO == "resolve_bad_image" else IMAGE}}}})
    elif kind == "open":
        send({{"opened": {{"slot": 0 if SCENARIO == "open_zero_slot" else rid}}}})
    elif kind == "call":
        if SCENARIO == "disconnect_call":
            sys.exit(0)
        if SCENARIO == "reorder":
            first, original = rid, req
            rid, req = json.loads(next(sys.stdin))
            assert rid > first
            outcome("succeeded", "known-not-applied", req["call"]["args"])
            rid = first
            outcome("succeeded", "known-not-applied", original["call"]["args"])
        elif SCENARIO == "cancel_call":
            with open(MARKER, "w") as marker:
                marker.write("started\n")
            target, cancel = json.loads(next(sys.stdin))
            note({{"id": target, "request": cancel}})
            outcome("cancelled", "unknown")
        else:
            outcome("succeeded", "known-not-applied")
    elif kind == "close":
        if SCENARIO == "lost_close":
            sys.exit(0)
        send("closed")
"#
    )
}

fn run(fx: &Fixture, action: &str, backend: Option<&Path>) -> Output {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", CHILD, "--ignored", "--nocapture"])
        .env("NXA_COMPANION_TEST", action)
        .env("TEST_PROVIDER_KEY", "fixture-only")
        .env("NXA_COMPANION_WORKSPACE", &fx.workspace)
        .env("HOME", fx.root.join("home"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in [
        "NXA_CONFIG",
        "XDG_STATE_HOME",
        "DOCKER_HOST",
        "DOCKER_CONTEXT",
        "DOCKER_TLS_VERIFY",
        "DOCKER_CERT_PATH",
    ] {
        command.env_remove(name);
    }
    if let Some(backend) = backend {
        command.env("NXA_CONTAINER_BACKEND", backend);
    } else {
        command.env_remove("NXA_CONTAINER_BACKEND");
    }
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child {action} did not terminate");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "child {action} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn entries(fx: &Fixture) -> Vec<Value> {
    let text = fs::read_to_string(&fx.log).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn requests<'a>(logged: &'a [Value], kind: &str) -> Vec<&'a Value> {
    logged
        .iter()
        .filter(|entry| entry["request"].get(kind).is_some())
        .collect()
}
fn slots(logged: &[Value], kind: &str) -> Vec<Value> {
    requests(logged, kind)
        .iter()
        .map(|entry| entry["request"].get(kind).unwrap()["slot"].clone())
        .collect()
}

#[test]
fn negotiates_and_rejects_untrusted_backends() {
    let fx = Fixture::new();
    run(&fx, "unavailable", None);
    assert!(!fx.log.exists());
    let real = install(&fx, "resolve_ok");
    let link = fx.root.join("backend-link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    run(&fx, "unavailable", Some(&link));
    fs::set_permissions(&real, fs::Permissions::from_mode(0o722)).unwrap();
    run(&fx, "unavailable", Some(&real));
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!fx.log.exists());
    run(&fx, "resolve_ok", Some(&real));
    let logged = entries(&fx);
    assert_eq!(logged.len(), 2, "{logged:?}");
    assert_eq!(logged[1]["id"], 2);
    assert_eq!(logged[1]["request"]["resolve"]["reference"], "test:tag");
    let backend = install(&fx, "resolve_refused");
    fs::remove_file(&fx.log).unwrap();
    run(&fx, "resolve_refused", Some(&backend));
    assert_eq!(entries(&fx).len(), 2);
    for scenario in ["bad_version", "bad_capability", "slow"] {
        let _ = fs::remove_file(&fx.log);
        let backend = install(&fx, scenario);
        run(&fx, "resolve_unavailable", Some(&backend));
        let logged = entries(&fx);
        assert_eq!(logged.len(), 1, "{scenario}: {logged:?}");
        assert_eq!(
            logged[0]["request"]["hello"],
            json!({"version": 1, "capability": "container.lifecycle-v1"})
        );
    }
}

#[test]
fn rejects_stale_or_malformed_peer_replies() {
    let fx = Fixture::new();
    for (scenario, action) in [
        ("resolve_stale_reply", "resolve_unavailable"),
        ("resolve_bad_image", "resolve_unavailable"),
        ("resolve_malformed", "resolve_unavailable"),
        ("open_zero_slot", "open_unavailable"),
    ] {
        let _ = fs::remove_file(&fx.log);
        let backend = install(&fx, scenario);
        run(&fx, action, Some(&backend));
        let logged = entries(&fx);
        assert_eq!(logged.len(), 2, "{scenario}: {logged:?}");
        assert_eq!(logged[0]["id"], 1, "{scenario}");
    }
}

#[test]
fn disconnect_after_single_write_is_uncertain_without_retry() {
    let fx = Fixture::new();
    let backend = install(&fx, "disconnect_call");
    run(&fx, "uncertain", Some(&backend));
    let logged = entries(&fx);
    let opens = requests(&logged, "open");
    let calls = requests(&logged, "call");
    assert_eq!(opens.len(), 1, "{logged:?}");
    assert_eq!(calls.len(), 1, "{logged:?}");
    assert_eq!(calls[0]["request"]["call"]["tool"], "host_write");
    assert_eq!(calls[0]["request"]["call"]["slot"], opens[0]["id"]);
}

#[test]
fn cancellation_during_call_is_forwarded_to_peer() {
    let fx = Fixture::new();
    let backend = install(&fx, "cancel_call");
    run(&fx, "cancel", Some(&backend));
    let logged = entries(&fx);
    let calls = requests(&logged, "call");
    let cancels = requests(&logged, "cancel");
    assert_eq!(calls.len(), 1, "{logged:?}");
    assert_eq!(cancels.len(), 1, "{logged:?}");
    assert_eq!(cancels[0]["id"], 0);
    assert_eq!(cancels[0]["request"]["cancel"]["target"], calls[0]["id"]);
}

#[test]
fn concurrent_slots_route_reversed_replies_and_lost_close_blocks_replacement() {
    let fx = Fixture::new();
    run(&fx, "reorder", Some(&install(&fx, "reorder")));
    let logged = entries(&fx);
    assert_eq!(requests(&logged, "hello").len(), 1);
    assert_eq!(requests(&logged, "open").len(), 2);
    fs::remove_file(&fx.log).unwrap();
    run(&fx, "lost_close", Some(&install(&fx, "lost_close")));
    let logged = entries(&fx);
    assert_eq!(requests(&logged, "open").len(), 1);
    assert_eq!(requests(&logged, "close").len(), 1);
}

#[test]
fn plan_denial_mode_switch_stale_scope_and_close() {
    let fx = Fixture::new();
    let backend = install(&fx, "normal");
    let output = run(&fx, "plan", Some(&backend));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("cleanup unconfirmed"));
    let logged = entries(&fx);
    let opens: Vec<_> = requests(&logged, "open")
        .iter()
        .map(|entry| entry["id"].clone())
        .collect();
    assert_eq!(opens.len(), 3, "{logged:?}");
    assert_eq!(slots(&logged, "close"), opens);
    assert_eq!(slots(&logged, "call"), opens[..2].to_vec());
}

fn bind_scope(port: &Port) -> ApprovedScope {
    port.bind_dispatch_scope(ApprovedScope::new("/workspace").unwrap())
        .unwrap()
}
fn invoke(
    port: &Port,
    name: &str,
    args: Value,
    scope: ApprovedScope,
    token: CancellationToken,
) -> ToolOutcome {
    let call = ToolCall::new(
        RunId::new("companion-run").unwrap(),
        TurnId::new("companion-turn").unwrap(),
        CallId::new("companion-call").unwrap(),
        ToolId::new(name, M0_REVISION).unwrap(),
        NormalizedArgs::new(args.to_string()).unwrap(),
    );
    let context = ToolContext::new(1024, Duration::from_secs(8), false, scope)
        .unwrap()
        .with_control(token, Instant::now() + Duration::from_secs(8));
    port.execute(&call, &context)
}
fn list_call(port: &Port, scope: ApprovedScope) -> ToolOutcome {
    invoke(
        port,
        "host_list",
        json!({"path": "/workspace"}),
        scope,
        CancellationToken::new(),
    )
}
fn port<'a>(tools: &'a [ToolRegistration], name: &str) -> &'a Port {
    tools
        .iter()
        .map(ToolRegistration::port)
        .find(|p| p.describe().id().name() == name)
        .unwrap()
}

#[test]
#[ignore = "spawned by companion integration tests"]
fn child_case() {
    let Ok(action) = std::env::var("NXA_COMPANION_TEST") else {
        return;
    };
    let workspace = PathBuf::from(std::env::var_os("NXA_COMPANION_WORKSPACE").unwrap());
    let open =
        || tool_registrations_with_settings(&workspace, &image('a'), &image('b'), &settings());
    match action.as_str() {
        "unavailable" => {
            assert_eq!(resolve_local_image("test:tag"), Err(unavailable()));
            assert_eq!(open().err().unwrap(), unavailable());
        }
        "resolve_unavailable" => assert_eq!(resolve_local_image("test:tag"), Err(unavailable())),
        "resolve_ok" => assert_eq!(resolve_local_image("test:tag").unwrap(), image('c')),
        "resolve_refused" => assert_eq!(
            resolve_local_image("test:tag"),
            Err(ContainerError::InvalidImage)
        ),
        "open_unavailable" => assert_eq!(open().err().unwrap(), unavailable()),
        "lost_close" => {
            let tools = open().unwrap();
            let list = port(&tools, "host_list");
            assert!(list.prepare_run_mode(true).is_err());
            assert_eq!(list.backend_state(), nxa_core::BackendState::Unavailable);
        }
        "reorder" => {
            let slots = [open().unwrap(), open().unwrap()];
            std::thread::scope(|scope| {
                for (index, tools) in slots.iter().enumerate() {
                    scope.spawn(move || {
                        let read = port(tools, "host_read");
                        let args = json!({"path": format!("file-{index}")});
                        let out = invoke(
                            read,
                            "host_read",
                            args.clone(),
                            bind_scope(read),
                            CancellationToken::new(),
                        );
                        assert_eq!(out.content(), args.to_string());
                    });
                }
            });
        }
        "uncertain" => {
            let tools = open().unwrap();
            let write = port(&tools, "host_write");
            let out = invoke(
                write,
                "host_write",
                json!({"path":"x","content":"once"}),
                bind_scope(write),
                CancellationToken::new(),
            );
            assert_eq!(
                (out.status(), out.effect(), out.evidence()),
                (
                    ExecutionStatus::Failed,
                    EffectState::Unknown,
                    Evidence::Uncertain
                )
            );
        }
        "cancel" => {
            let tools = open().unwrap();
            let list = port(&tools, "host_list");
            let token = CancellationToken::new();
            let waiter = token.clone();
            let marker = workspace.parent().unwrap().join("marker");
            let thread = std::thread::spawn(move || {
                let end = Instant::now() + Duration::from_secs(3);
                while !marker.exists() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(5));
                }
                waiter.cancel();
            });
            let out = invoke(
                list,
                "host_list",
                json!({"path": "/workspace"}),
                bind_scope(list),
                token,
            );
            thread.join().unwrap();
            assert_eq!(
                (out.status(), out.effect()),
                (ExecutionStatus::Cancelled, EffectState::Unknown),
                "{}",
                out.content()
            );
        }
        "plan" => {
            let tools = open().unwrap();
            let list = port(&tools, "host_list");
            let write = port(&tools, "host_write");
            let build = bind_scope(list);
            assert_eq!(
                list_call(list, build.clone()).status(),
                ExecutionStatus::Succeeded
            );
            list.prepare_run_mode(true).unwrap();
            let plan = bind_scope(list);
            assert_ne!(plan, build);
            assert_eq!(
                list_call(list, build.clone()).status(),
                ExecutionStatus::Denied
            );
            let denied = invoke(
                write,
                "host_write",
                json!({"path": "/workspace/x", "content": "x"}),
                plan.clone(),
                CancellationToken::new(),
            );
            assert_eq!(
                (denied.status(), denied.effect()),
                (ExecutionStatus::Denied, EffectState::NotStarted)
            );
            assert_eq!(
                list_call(list, plan.clone()).status(),
                ExecutionStatus::Succeeded
            );
            list.prepare_run_mode(false).unwrap();
            let rebuilt = bind_scope(list);
            assert_ne!(rebuilt, plan);
            assert_ne!(rebuilt, build);
            drop(tools);
        }
        other => panic!("unknown companion test action: {other}"),
    }
}
