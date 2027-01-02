use super::*;
use nxa_bootstrap::inbox::{InboxInput, PromptReceipt, PromptReceiptState};
use nxa_core::{EventPayload, PersistenceState, RunEvent, RunFinished, RunOutcome};

fn drain_event(session: &SessionId, run: &RunId, seq: u64, terminal: bool) -> RunEvent {
    let payload = if terminal {
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                .expect("terminal fixture"),
        )
    } else {
        EventPayload::RunStarted {
            request: RequestId::new("drain-request").expect("request fixture"),
        }
    };
    RunEvent::new(session.clone(), run.clone(), seq, payload)
}

#[test]
fn drain_scoped_run_resumes_when_legacy_sse_relieves_backpressure() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("unit executor builds");
    let server = Arc::new(Server::scripted_for_tests(runtime.handle().clone()));
    let session_id = SessionId::new("drain-session").expect("session id");
    let token = match server.build_session(
        session_id.clone(),
        None,
        None,
        None,
        false,
        false,
        Some(Box::new(|_, token| {
            token.is_none_or(|token| token == "grant")
        })),
        false,
    ) {
        Ok(token) => token,
        Err(error) => panic!("session builds: {} {}", error.status(), error.message()),
    };
    let entry = server.session(&token).expect("session registered");
    let (_data_tx, data_rx) = mpsc::channel(8);
    let (control_tx, control_rx) = mpsc::channel(2);
    *entry.data.lock().expect("data lockable") = data_rx;
    *entry.control.lock().expect("control lockable") = control_rx;

    let target = RunId::new("drain-target").expect("target run");
    let foreign_stashed = RunId::new("drain-foreign-stashed").expect("foreign run");
    let foreign_waiting = RunId::new("drain-foreign-waiting").expect("foreign run");
    let command = SubmitCommand::new(
        RequestId::new("submit-drain").expect("request"),
        session_id.clone(),
        "queued",
        "extension",
    )
    .expect("command fixture");
    entry
        .inbox
        .lock()
        .expect("inbox lockable")
        .receipts
        .push_back(PromptReceipt {
            id: RequestId::new("submission-drain").expect("submission"),
            state: PromptReceiptState::Started {
                input: InboxInput::User(command, None, false),
                run: target.clone(),
                stream_done: false,
                steer_run: None,
            },
        });

    let stashed = drain_event(&session_id, &foreign_stashed, 1, true);
    let waiting = drain_event(&session_id, &foreign_waiting, 0, false);
    let terminal = drain_event(&session_id, &target, 1, true);
    {
        let mut pending = entry.pending.lock().unwrap();
        assert!(pending.push(drain_event(&session_id, &foreign_stashed, 0, false)));
        pending.overflow = Some((stashed.clone(), pending_event_bytes(&stashed)));
    }
    control_tx.try_send(waiting.clone()).expect("waiting event");
    control_tx.try_send(terminal).expect("terminal event");
    entry
        .scoped_observed
        .lock()
        .unwrap()
        .push_back(target.clone());
    *entry.streaming.lock().unwrap() = true;
    let guard = ScopedDrainGuard {
        server: Arc::clone(&server),
        entry: Arc::clone(&entry),
    };
    server.drain_scoped_run(&entry, &target);
    drop(guard);
    {
        let pending = entry.pending.lock().expect("pending lockable");
        assert_eq!(
            pending
                .overflow
                .as_ref()
                .map(|(event, _)| event)
                .expect("existing overflow remains"),
            &stashed
        );
        assert!(!pending.can_receive_more());
    }
    assert!(!*entry.streaming.lock().unwrap());
    assert_eq!(
        entry.pending.lock().unwrap().deferred_drains.front(),
        Some(&target)
    );
    let done = entry
        .inbox
        .lock()
        .expect("inbox lockable")
        .receipts
        .front()
        .is_some_and(|receipt| {
            matches!(
                receipt.state,
                PromptReceiptState::Started {
                    stream_done: true,
                    ..
                }
            )
        });
    assert!(!done, "interrupted drain must not mark a terminal consumed");

    let wire = super::super::loopback_exchange(
        &server,
        &format!(
            "GET /sessions/{token}/runs/{}/events",
            foreign_stashed.as_str()
        ),
    );
    assert!(wire.contains("run-finished"), "{wire}");
    assert!(!wire.contains(target.as_str()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while *entry.streaming.lock().unwrap() {
        assert!(
            Instant::now() < deadline,
            "drainer did not release the slot"
        );
        std::thread::yield_now();
    }
    let done = entry
        .inbox
        .lock()
        .expect("inbox lockable")
        .receipts
        .front()
        .is_some_and(|receipt| {
            matches!(
                receipt.state,
                PromptReceiptState::Started {
                    stream_done: true,
                    ..
                }
            )
        });
    assert!(
        done,
        "background terminal consumption completes the receipt"
    );
    let pending = entry.pending.lock().expect("pending lockable");
    assert!(pending.deferred_drains.is_empty());
    assert_eq!(pending.events, vec![waiting]);
    drop(pending);
    assert!(entry.control.lock().unwrap().try_recv().is_err());
}

#[test]
fn consumed_terminal_marks_receipt_done_even_when_revocation_prevents_delivery() {
    use std::collections::BTreeSet;
    use std::io::Read;
    use std::net::TcpListener;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("unit executor builds");
    let control = Arc::new(nxa_extensions::control::ExtensionControl::new());
    control.set_now(0).unwrap();
    let installation = "a".repeat(64);
    let token = control
        .issue(nxa_extensions::control::GrantSpec {
            principal: "planner".into(),
            installation: installation.clone(),
            generation: 1,
            project: "project-1".into(),
            models: vec!["m".into()],
            operations: BTreeSet::from([
                nxa_extensions::control::Operation::SessionCreate,
                nxa_extensions::control::Operation::RunObserve,
            ]),
            max_sessions: 1,
            max_runs: 1,
            expires_ms: 10_000,
        })
        .unwrap();
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_extension_control(Arc::clone(&control));
    let session_id = SessionId::new("receipt-session").expect("session id");
    let lease = control
        .lease_session(
            &token,
            &installation,
            nxa_extensions::control::Operation::SessionCreate,
            session_id.as_str(),
        )
        .unwrap();
    let session = match server.build_session(
        session_id.clone(),
        None,
        None,
        None,
        false,
        false,
        Some(owner(lease)),
        false,
    ) {
        Ok(session) => session,
        Err(error) => panic!("session builds: {} {}", error.status(), error.message()),
    };
    let entry = server.session(&session).expect("session registered");
    let run = RunId::new("receipt-run").expect("run id");
    entry.extension_runs.lock().unwrap().push_back((
        run.clone(),
        ExtensionQueueScope {
            token: token.clone(),
            installation: installation.clone(),
            session: session.clone(),
            profile: None,
            operation_scope: nxa_extensions::control::OperationScope {
                principal: "planner".into(),
                installation: installation.clone(),
                generation: 1,
            },
            operation_id: None,
        },
    ));
    let command = SubmitCommand::new(
        RequestId::new("submit-receipt").unwrap(),
        session_id.clone(),
        "queued",
        "extension",
    )
    .unwrap();
    entry
        .inbox
        .lock()
        .unwrap()
        .receipts
        .push_back(PromptReceipt {
            id: RequestId::new("submission-receipt").unwrap(),
            state: PromptReceiptState::Started {
                input: InboxInput::User(command, None, false),
                run: run.clone(),
                stream_done: false,
                steer_run: None,
            },
        });
    let (data_tx, data_rx) = mpsc::channel(4);
    let (_control_tx, control_rx) = mpsc::channel(4);
    *entry.data.lock().unwrap() = data_rx;
    *entry.control.lock().unwrap() = control_rx;
    data_tx
        .try_send(drain_event(&session_id, &run, 0, false))
        .unwrap();
    data_tx
        .try_send(drain_event(&session_id, &run, 1, true))
        .unwrap();
    let hook_control = Arc::clone(&control);
    let hook_token = token.clone();
    server.extension_after_terminal_consumed = Some(Arc::new(move || {
        assert!(hook_control.revoke(&hook_token));
    }));
    let server = Arc::new(server);

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    let mut headers = HashMap::new();
    headers.insert("x-nxa-grant".into(), token);
    headers.insert("x-nxa-installation".into(), installation);
    let request = Request {
        method: "GET".into(),
        path: format!(
            "/extensions/v1/sessions/{session}/runs/{}/events",
            run.as_str()
        ),
        headers,
        body: Vec::new(),
    };
    assert!(
        server
            .extension_events_route(&request, &control, &mut stream)
            .is_none()
    );
    drop(stream);
    let mut wire = String::new();
    client.read_to_string(&mut wire).unwrap();
    assert!(wire.contains("run.started"), "{wire}");
    assert!(!wire.contains("run.finished"), "{wire}");
    let done = entry
        .inbox
        .lock()
        .unwrap()
        .receipts
        .front()
        .is_some_and(|receipt| {
            matches!(
                receipt.state,
                PromptReceiptState::Started {
                    stream_done: true,
                    ..
                }
            )
        });
    assert!(
        done,
        "a consumed terminal completes the receipt even without delivery"
    );
    assert!(!*entry.streaming.lock().unwrap());
}
