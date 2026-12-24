#![forbid(unsafe_code)]

//! Real-child coverage for the `nxa-wire` stdio client.
//!
//! Every child runs with an isolated `HOME`/`XDG_*` environment and the
//! scripted provider. All waits are bounded; a stuck child is killed by the
//! client's exit path.

use std::ffi::OsString;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use nxa_core::{
    ApproveCommand, CancelCommand, CommandReply, DenyCommand, EventPayload, GetSnapshotCommand,
    RequestId, RunId, SessionId, SubmitCommand,
};
use nxa_wire::{ClientError, Op, SpawnOptions, StdioClient, decode_snapshot};
use tokio::sync::mpsc;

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
            "nxa-client-{label}-{}-{}",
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

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("current-thread runtime")
}

fn args(extra: &[&str]) -> Vec<OsString> {
    std::iter::once("--stdio")
        .chain(extra.iter().copied())
        .map(OsString::from)
        .collect()
}

fn options(home: &TempDir) -> SpawnOptions {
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

fn spawn(home: &TempDir, extra: &[&str]) -> StdioClient {
    let (client, ready) = StdioClient::spawn_with_options(&bin(), &args(extra), options(home))
        .expect("client spawns and handshakes");
    assert_eq!(ready.protocol, 1);
    client
}

fn create(client: &StdioClient) -> SessionId {
    let runtime = runtime();
    let reply = runtime
        .block_on(client.request(
            Op::SessionCreate {
                model: None,
                project_root: None,
                helpers: false,
            },
            WAIT,
        ))
        .expect("session.create replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    SessionId::new(
        reply.result.as_ref().expect("result")["session"]
            .as_str()
            .expect("session id"),
    )
    .expect("valid session id")
}

fn submit(client: &StdioClient, session: &SessionId, id: &str, input: &str) -> nxa_core::RunId {
    let runtime = runtime();
    let command = SubmitCommand {
        request: RequestId::new(format!("req-{id}")).unwrap(),
        session: session.clone(),
        input: input.to_owned(),
        images: Vec::new(),
        profile: "stdio-client-test".to_owned(),
        read_only: false,
    };
    let reply = runtime
        .block_on(client.request(
            Op::Submit {
                command,
                skill: None,
                model: None,
            },
            WAIT,
        ))
        .expect("submit replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    nxa_core::RunId::new(
        reply.result.as_ref().expect("result")["run"]
            .as_str()
            .expect("run id"),
    )
    .expect("valid run id")
}

fn next_event(receiver: &mut mpsc::Receiver<nxa_core::RunEvent>) -> nxa_core::RunEvent {
    let runtime = runtime();
    match runtime.block_on(async { tokio::time::timeout(WAIT, receiver.recv()).await }) {
        Ok(Some(event)) => event,
        Ok(None) => panic!("session event stream closed early"),
        Err(_) => panic!("session event stream timed out"),
    }
}

fn collect_until_terminal(
    receiver: &mut mpsc::Receiver<nxa_core::RunEvent>,
) -> Vec<nxa_core::RunEvent> {
    let mut events = Vec::new();
    loop {
        let event = next_event(receiver);
        let terminal = matches!(event.payload(), EventPayload::RunFinished(_));
        events.push(event);
        if terminal {
            return events;
        }
    }
}

fn approval(receiver: &mut mpsc::Receiver<nxa_core::RunEvent>) -> nxa_core::ApprovalNotice {
    loop {
        let event = next_event(receiver);
        if let EventPayload::ApprovalRequired(notice) = event.payload() {
            return notice.clone();
        }
    }
}

fn collect_until_terminal_approved(
    client: &StdioClient,
    receiver: &mut mpsc::Receiver<nxa_core::RunEvent>,
    run: &nxa_core::RunId,
) -> Vec<nxa_core::RunEvent> {
    let mut events = Vec::new();
    loop {
        let event = next_event(receiver);
        if let EventPayload::ApprovalRequired(notice) = event.payload() {
            let runtime = runtime();
            let reply = runtime
                .block_on(client.request(
                    Op::Approve(ApproveCommand {
                        request: RequestId::new(format!("req-approve-{}", event.seq())).unwrap(),
                        approval: notice.approval.clone(),
                        run: run.clone(),
                        call: notice.call.clone(),
                    }),
                    WAIT,
                ))
                .expect("approve replies");
            assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
        }
        let terminal = matches!(event.payload(), EventPayload::RunFinished(_));
        events.push(event);
        if terminal {
            return events;
        }
    }
}

#[test]
fn spawn_reports_ready_and_shutdown_reaps_within_the_bound() {
    let home = TempDir::new("ready");
    let client = spawn(&home, &["--scripted-provider"]);
    let started = Instant::now();
    client.shutdown(Duration::from_secs(5));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "shutdown must reap within its bound"
    );
}

#[test]
fn create_submit_streams_in_sequence_and_finishes() {
    let home = TempDir::new("run");
    let client = spawn(&home, &["--scripted-provider"]);
    let session = create(&client);
    let mut receiver = client.register_session(session.clone());
    let run = submit(&client, &session, "one", "hello");

    let mut events = collect_until_terminal_approved(&client, &mut receiver, &run);
    // Control and data events travel on separate channels, so delivery order
    // is not the runtime's sequence order. The frontend reorders; this test
    // checks the decoded sequence itself.
    events.sort_by_key(nxa_core::RunEvent::seq);
    let mut last = None;
    for event in &events {
        assert_eq!(event.session(), &session);
        assert_eq!(event.run(), &run);
        if let Some(previous) = last {
            assert!(event.seq() > previous, "per-run sequence must increase");
        }
        last = Some(event.seq());
    }
    match events.last().expect("terminal").payload() {
        EventPayload::RunFinished(finished) => {
            assert_eq!(finished.outcome(), nxa_core::RunOutcome::Completed);
        }
        other => panic!("expected run-finished, got {other:?}"),
    }
    client.shutdown(Duration::from_secs(5));
}

#[test]
fn approval_denial_reaches_the_child_runtime() {
    let home = TempDir::new("deny");
    let client = spawn(&home, &["--scripted-provider"]);
    let session = create(&client);
    let mut receiver = client.register_session(session.clone());
    let run = submit(&client, &session, "deny", "deny-tool");
    let notice = approval(&mut receiver);

    let runtime = runtime();
    let reply = runtime
        .block_on(client.request(
            Op::Deny(DenyCommand {
                request: RequestId::new("req-deny").unwrap(),
                approval: notice.approval.clone(),
                run: run.clone(),
                call: notice.call.clone(),
            }),
            WAIT,
        ))
        .expect("deny replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");

    let mut denied = None;
    loop {
        let event = next_event(&mut receiver);
        if let EventPayload::ToolFinished(info) = event.payload()
            && info.call == notice.call
        {
            denied = Some(info.outcome.status());
        }
        if let EventPayload::RunFinished(finished) = event.payload() {
            assert_eq!(finished.outcome(), nxa_core::RunOutcome::Completed);
            break;
        }
    }
    assert_eq!(denied, Some(nxa_core::ExecutionStatus::Denied));
    client.shutdown(Duration::from_secs(5));
}

#[test]
fn cancel_stops_an_active_run() {
    let home = TempDir::new("cancel");
    let client = spawn(&home, &["--scripted-provider"]);
    let session = create(&client);
    let mut receiver = client.register_session(session.clone());
    let run = submit(&client, &session, "cancel", "cancel-tool");
    let _notice = approval(&mut receiver);

    let runtime = runtime();
    let reply = runtime
        .block_on(client.request(
            Op::Cancel(CancelCommand {
                request: RequestId::new("req-cancel").unwrap(),
                run,
            }),
            WAIT,
        ))
        .expect("cancel replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    let events = collect_until_terminal(&mut receiver);
    match events.last().expect("terminal").payload() {
        EventPayload::RunFinished(finished) => {
            assert_eq!(finished.outcome(), nxa_core::RunOutcome::Cancelled);
        }
        other => panic!("expected run-finished, got {other:?}"),
    }
    client.shutdown(Duration::from_secs(5));
}

#[test]
fn snapshot_round_trips_after_a_run() {
    let home = TempDir::new("snapshot");
    let client = spawn(&home, &["--scripted-provider"]);
    let session = create(&client);
    let mut receiver = client.register_session(session.clone());
    let run = submit(&client, &session, "snapshot", "hello");
    let _events = collect_until_terminal_approved(&client, &mut receiver, &run);

    let runtime = runtime();
    let reply = runtime
        .block_on(client.request(
            Op::Snapshot(GetSnapshotCommand {
                request: RequestId::new("req-snapshot").unwrap(),
                run: run.clone(),
            }),
            WAIT,
        ))
        .expect("snapshot replies");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    let snapshot = decode_snapshot(reply.result.as_ref().expect("result")).expect("snapshot");
    assert_eq!(snapshot.run(), &run);
    assert_eq!(
        snapshot.lifecycle(),
        nxa_core::RunLifecycle::Finalized(nxa_core::RunOutcome::Completed)
    );
    client.shutdown(Duration::from_secs(5));
}

#[cfg(unix)]
#[test]
fn killed_child_resolves_pending_requests_and_closes_sessions() {
    let home = TempDir::new("killed");
    let client = spawn(&home, &["--scripted-provider"]);
    let session = create(&client);
    let mut receiver = client.register_session(session.clone());
    let _run = submit(&client, &session, "killed", "cancel-tool");
    let _notice = approval(&mut receiver);

    let pid = client.id().expect("child pid");
    let stopped = Command::new("kill")
        .args(["-STOP", &pid.to_string()])
        .status()
        .expect("kill -STOP runs");
    assert!(stopped.success());

    let stop_runtime = runtime();
    let (request, ()) = stop_runtime.block_on(async {
        tokio::join!(
            client.request(
                Op::SessionClose {
                    session: session.clone()
                },
                Duration::from_secs(5)
            ),
            async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                client.kill().expect("child is killed");
            }
        )
    });
    match request {
        Err(ClientError::BackendExited) => {}
        other => panic!("pending request must resolve to BackendExited, got {other:?}"),
    }

    let drain_runtime = runtime();
    let mut finished = false;
    loop {
        match drain_runtime.block_on(async { tokio::time::timeout(WAIT, receiver.recv()).await }) {
            Ok(Some(event)) => {
                if matches!(event.payload(), EventPayload::RunFinished(_)) {
                    finished = true;
                }
            }
            Ok(None) => break,
            Err(_) => panic!("session stream did not close after the child exited"),
        }
    }
    assert!(!finished, "the client must never synthesize RunFinished");
    client.shutdown(Duration::from_secs(5));
}

#[cfg(unix)]
#[test]
fn garbage_child_is_a_protocol_error_and_is_reaped() {
    let started = Instant::now();
    let error = match StdioClient::spawn(
        Path::new("/bin/sh"),
        &[
            OsString::from("-c"),
            OsString::from("echo garbage; sleep 5"),
        ],
    ) {
        Ok(_) => panic!("garbage output must fail the handshake"),
        Err(error) => error,
    };
    assert!(
        matches!(error, ClientError::Protocol(_)),
        "expected Protocol, got {error:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the failed child must be killed and reaped immediately"
    );
}

#[test]
fn stale_reply_is_a_normal_reply_not_an_error() {
    let home = TempDir::new("stale");
    let client = spawn(&home, &["--scripted-provider"]);
    let reply = runtime()
        .block_on(client.request(
            Op::Cancel(CancelCommand {
                request: RequestId::new("req-stale").unwrap(),
                run: RunId::new("run-never-started").unwrap(),
            }),
            WAIT,
        ))
        .expect("a stale target is a reply, not a client error");
    assert_eq!(reply.reply, CommandReply::StaleOrUnknownTarget);
    assert!(
        matches!(&reply.error, Some(error) if error.code == "unknown-target"),
        "{reply:?}"
    );
    assert!(reply.result.is_none(), "{reply:?}");
    client.shutdown(Duration::from_secs(5));
}

#[cfg(unix)]
#[test]
fn unsolicited_reply_is_counted_and_ignored() {
    // The fake child emits a reply for an id the client never sent, then
    // answers the real request by id. The anomaly must be counted and the
    // real request must still complete with its own reply.
    let script = r#"
read -r hello
printf '%s\n' '{"v":1,"kind":"ready","protocol":1,"server":"nxa-fake/0","capabilities":[],"limits":{"max_frame_bytes":1048576,"max_pending_requests":64,"max_sessions":8}}'
printf '%s\n' '{"v":1,"kind":"reply","id":"never-sent","reply":"busy","error":{"category":"resource-limit","code":"too-many-requests","retry":"retry-after-backoff"}}'
read -r line
id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
printf '{"v":1,"kind":"reply","id":"%s","reply":"accepted"}\n' "$id"
sleep 1
"#;
    let (client, ready) = StdioClient::spawn(
        Path::new("/bin/sh"),
        &[OsString::from("-c"), OsString::from(script)],
    )
    .expect("fake child handshakes");
    assert_eq!(ready.protocol, 1);
    let reply = runtime()
        .block_on(client.request(
            Op::SessionClose {
                session: SessionId::new("session-fake").expect("session id"),
            },
            WAIT,
        ))
        .expect("the real request still completes");
    assert_eq!(reply.reply, CommandReply::Accepted, "{reply:?}");
    assert!(reply.error.is_none(), "{reply:?}");
    assert_eq!(
        client.unsolicited_replies(),
        1,
        "the unsolicited reply is counted, not mis-correlated"
    );
    client.shutdown(Duration::from_secs(5));
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn shared_history_allows_two_clients_to_open_independent_sessions() {
    let home = TempDir::new("shared");
    let history = TempDir::new("shared-store");
    let args = [
        "--scripted-provider",
        "--history",
        history.path.to_str().unwrap(),
    ];
    let first = spawn(&home, &args);
    let second = spawn(&home, &args);
    let a = create(&first);
    let b = create(&second);
    assert_ne!(a, b);
    submit(&first, &a, "one", "first");
    submit(&second, &b, "two", "second");
    first.shutdown(WAIT);
    second.shutdown(WAIT);
    let store = nxa_session::DirectorySessionStore::open_unified(&history.path).unwrap();
    assert!(store.metadata(&a).unwrap().is_some());
    assert!(store.metadata(&b).unwrap().is_some());
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn locked_history_is_a_startup_failure() {
    let home = TempDir::new("locked");
    let history = TempDir::new("locked-store");
    let history_arg = history.path.to_str().expect("history path");
    let _owner = spawn(&home, &["--scripted-provider", "--history", history_arg]);
    let error = match StdioClient::spawn_with_options(
        &bin(),
        &args(&["--scripted-provider", "--history", history_arg]),
        options(&home),
    ) {
        Ok(_) => panic!("a second writer must fail startup"),
        Err(error) => error,
    };
    assert!(
        matches!(error, ClientError::StartupFailed { .. }),
        "expected StartupFailed, got {error:?}"
    );
}
