use super::*;

/// Recording is idempotent per run because the map entry is consumed on
/// the first call: a second terminal event, or a client that abandons
/// the stream after one, cannot inflate a model's use count or leave a
/// stale attribution behind for a later run.
#[test]
fn recording_consumes_the_attribution_and_is_not_repeatable() {
    let (server, _runtime) = server_with_gated_config();
    server
        .run_models
        .lock()
        .expect("run model map lockable")
        .insert("run-x".to_owned(), "gated-fast".to_owned());

    server.record_model_use("run-x");
    assert_eq!(
        server.config.lock().expect("config lockable").recent(),
        ["gated-fast".to_owned()],
        "the recorded use is visible immediately"
    );
    assert!(
        server
            .run_models
            .lock()
            .expect("run model map lockable")
            .is_empty(),
        "the attribution is consumed, not left behind"
    );

    server.record_model_use("run-x");
    assert_eq!(
        server.config.lock().expect("config lockable").recent(),
        ["gated-fast".to_owned()],
        "a second terminal event records nothing further"
    );
}
#[test]
fn usage_attribution_remains_locked_until_configuration_is_updated() {
    let (server, _runtime) = server_with_gated_config();
    let server = Arc::new(server);
    server
        .run_models
        .lock()
        .expect("map lockable")
        .insert("run-x".to_owned(), "gated-fast".to_owned());
    let config = server.config.lock().expect("config lockable");
    let recorder = Arc::clone(&server);
    let worker = std::thread::spawn(move || recorder.record_model_use("run-x"));

    // Block the save at the config lock, then verify another caller cannot
    // mistake the consumed association for a completed save.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let locked = loop {
        match server.run_models.try_lock() {
            Err(std::sync::TryLockError::WouldBlock) => break true,
            Err(std::sync::TryLockError::Poisoned(_)) => panic!("map poisoned"),
            Ok(_) => {}
        }
        if std::time::Instant::now() >= deadline {
            break false;
        }
        std::thread::yield_now();
    };
    drop(config);
    worker.join().expect("recording completes");
    assert!(
        locked,
        "the association stays locked while recording is pending"
    );
    server.record_model_use("run-x");
    assert_eq!(
        server.config.lock().expect("config lockable").recent(),
        &["gated-fast"]
    );
}
/// A run with no recorded model is skipped entirely: an unselected run
/// must not invent a recent entry or touch the document.
#[test]
fn an_unselected_run_records_nothing() {
    let (server, _runtime) = server_with_gated_config();
    server.record_model_use("run-without-selection");
    assert!(
        server
            .config
            .lock()
            .expect("config lockable")
            .recent()
            .is_empty()
    );
}
#[test]
fn rebind_during_session_hook_refuses_publication_without_refunding_the_new_owner() {
    use nxa_core::hooks::{HookOutcome, HookPoint, HookRegistration};
    use nxa_extensions::control::Operation::SessionCreate;
    let (mut server, _runtime) = server_with_gated_config();
    let (control, token) = extension_test_control();
    let installation = "a".repeat(64);
    let lease = control
        .lease_session(&token, &installation, SessionCreate, "same")
        .unwrap();
    let callback = {
        let control = control.clone();
        let token = token.clone();
        let installation = installation.clone();
        SessionHook {
            registration: HookRegistration::with_default_timeout(
                "rebind",
                HookPoint::BeforeSessionCreate,
                true,
            )
            .unwrap(),
            invoke: Arc::new(move |id| {
                control.release_session(&token, id.as_str());
                control
                    .bind_session(&token, &installation, SessionCreate, id.as_str())
                    .unwrap();
                Box::pin(async { Ok(HookOutcome::Continue) })
            }),
        }
    };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    server.set_session_lifecycle(Arc::new(SessionLifecycle::new(vec![callback], tx).unwrap()));
    let error = server
        .build_session(
            SessionId::new("same").unwrap(),
            None,
            None,
            None,
            false,
            false,
            Some(extension::owner(lease)),
            false,
        )
        .unwrap_err();
    assert_eq!(error.status(), 403);
    assert!(server.session("same").is_none());
    assert!(rx.try_recv().is_err());
    assert!(
        control
            .authorize_session(&token, &installation, SessionCreate, "same")
            .is_ok()
    );
}
#[test]
fn extension_replay_refuses_a_reclaimed_session_target() {
    let (control, token) = extension_test_control();
    control
        .bind_session(
            &token,
            &"a".repeat(64),
            nxa_extensions::control::Operation::SessionCreate,
            "sess-reclaimed",
        )
        .expect("session bound");
    let path = "/extensions/v1/sessions/sess-reclaimed/runs";
    let body = r#"{"input":"hello"}"#;
    let mut signature = format!("POST\0{path}\0").into_bytes();
    signature.extend_from_slice(body.as_bytes());
    let nxa_extensions::control::OperationReceipt::Reserved(ticket) = control
        .begin_operation(
            &token,
            &"a".repeat(64),
            nxa_extensions::control::Operation::RunSubmit,
            "replay-1",
            &signature,
        )
        .expect("fresh receipt")
    else {
        panic!("fresh receipt reserves");
    };
    ticket
        .finish(Some((201, br#"{"reply":"accepted","run":"r1"}"#.to_vec())))
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_extension_control(Arc::clone(&control));
    let server = Arc::new(server);
    let request = extension_test_request("POST", path, &token, Some("replay-1"), body);
    let response = server.extension_route(&request, &control);
    assert_eq!(
        response.status, 403,
        "a retained response cannot bypass a reclaimed live target"
    );
}
#[test]
fn revocation_during_admitted_dispatch_keeps_a_host_inspectable_record() {
    check_submit_revocation(false);
}
#[test]
fn revocation_after_run_creation_withholds_success_but_retains_correlation() {
    check_submit_revocation(true);
}
#[test]
fn revocation_before_queue_or_steer_insertion_refuses_and_refunds() {
    use nxa_extensions::control::{
        ExtensionControl, GrantSpec, Operation, OperationScope, ReceiptInspection,
    };

    for mode in ["queue", "steer"] {
        let (mock_port, provider_started, provider_release) = blocking_chat_provider();
        let (gate_entered, gate_entered_wait) = std::sync::mpsc::sync_channel(0);
        let (gate_release, gate_release_wait) = std::sync::mpsc::sync_channel(0);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        let root = std::env::temp_dir().join(format!(
            "nxa-extension-insertion-{mode}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut config = UserConfig::default_config();
        config
            .add_provider(
                ProviderProfile::new_with_protocol(
                    "mock",
                    "Mock",
                    AdapterKind::Direct,
                    nxa_config::ProtocolKind::ChatCompletions,
                    Some(format!("http://127.0.0.1:{mock_port}/v1")),
                    CredentialRef::env_var("HOME").expect("credential ref"),
                    "mock-model",
                )
                .expect("provider"),
            )
            .expect("provider admits");
        config
            .add_model(ModelEntry::new("m", "mock", "mock-model").expect("model"))
            .expect("model admits");
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                principal: "planner".into(),
                installation: "a".repeat(64),
                generation: 1,
                project: "default".into(),
                models: vec!["m".into()],
                operations: std::collections::BTreeSet::from([
                    Operation::SessionCreate,
                    Operation::RunSubmit,
                    Operation::QueueAdd,
                    Operation::RunSteer,
                ]),
                max_sessions: 1,
                max_runs: 2,
                expires_ms: 10_000,
            })
            .expect("grant issues");
        let mut server = Server::scripted_for_tests(runtime.handle().clone());
        server.set_config(config, None);
        server
            .set_tools_mode(ToolsMode::RealFiles { root: root.clone() })
            .expect("tools");
        server.set_auth_token(&"c".repeat(64)).expect("bearer");
        server.set_extension_control(Arc::clone(&control));
        let gate_release_wait = Mutex::new(gate_release_wait);
        let gate = Arc::new(move || {
            let _ = gate_entered.send(());
            gate_release_wait
                .lock()
                .expect("gate wait lockable")
                .recv_timeout(Duration::from_secs(5))
                .expect("release after revocation");
        });
        server.extension_before_insert = Some(gate);
        let server = Arc::new(server);

        let created = server.extension_route(
            &extension_test_request(
                "POST",
                "/extensions/v1/sessions",
                &token,
                Some("create-insertion"),
                r#"{"provider":"mock","model":"m"}"#,
            ),
            &control,
        );
        assert_eq!(created.status, 201);
        let created: Value = serde_json::from_slice(&created.body).unwrap();
        let session = created["session"].as_str().expect("session").to_owned();
        let runs = format!("/extensions/v1/sessions/{session}/runs");
        let seeded = server.extension_route(
            &extension_test_request(
                "POST",
                &runs,
                &token,
                Some("seed-run"),
                r#"{"input":"seed"}"#,
            ),
            &control,
        );
        assert_eq!(seeded.status, 201);
        let seeded: Value = serde_json::from_slice(&seeded.body).unwrap();
        let seed_run = seeded["run"].as_str().expect("seed run").to_owned();
        provider_started
            .recv_timeout(Duration::from_secs(5))
            .expect("seed provider reached");

        let operation_id = format!("{mode}-before-insert");
        let body = if mode == "queue" {
            r#"{"input":"queued","delivery":"queue","submission_id":"queued-before-insert"}"#
                .to_owned()
        } else {
            format!(
                r#"{{"input":"steered","delivery":"steer","submission_id":"steer-before-insert","run":"{seed_run}"}}"#
            )
        };
        let dispatch = {
            let server = Arc::clone(&server);
            let control = Arc::clone(&control);
            let token = token.clone();
            let runs = runs.clone();
            let operation_id = operation_id.clone();
            std::thread::spawn(move || {
                let request =
                    extension_test_request("POST", &runs, &token, Some(&operation_id), &body);
                server.extension_route(&request, &control)
            })
        };
        gate_entered_wait
            .recv_timeout(Duration::from_secs(5))
            .expect("gate reached before queue or steer insertion");
        let admitted = control.inspect(&token).expect("host inspect");
        assert_eq!(admitted.accepted_runs, if mode == "queue" { 2 } else { 1 });
        assert_eq!(admitted.reserved_runs, 0);
        let scope = OperationScope {
            principal: "planner".into(),
            installation: "a".repeat(64),
            generation: 1,
        };
        assert_eq!(
            control
                .inspect_operation(&scope, &operation_id)
                .unwrap()
                .state,
            ReceiptInspection::Pending
        );
        assert!(control.revoke(&token));
        gate_release.send(()).unwrap();
        let response = dispatch.join().expect("dispatch thread");
        assert_eq!(response.status, 401);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        assert!(body.get("run").is_none());
        assert!(body.get("reply").is_none());
        let finished = control.inspect(&token).expect("host inspect");
        assert!(finished.revoked);
        assert_eq!(
            finished.accepted_runs, 1,
            "revocation refusal leaves only the seed run charged"
        );
        assert_eq!(finished.reserved_runs, 0);
        let receipt = control
            .inspect_operation(&scope, &operation_id)
            .expect("refusal receipt");
        assert_eq!(receipt.state, ReceiptInspection::Finished { status: 401 });
        assert_eq!(
            receipt.correlation.session.as_deref(),
            Some(session.as_str())
        );
        if mode == "queue" {
            assert!(receipt.correlation.run.is_none());
        } else {
            assert_eq!(receipt.correlation.run.as_deref(), Some(seed_run.as_str()));
        }
        let entry = server.session(&session).expect("live session");
        assert!(
            entry
                .inbox
                .lock()
                .expect("inbox lockable")
                .waiting
                .is_empty()
        );
        assert_eq!(entry.extension_runs.lock().expect("runs lockable").len(), 1);
        assert_eq!(
            entry
                .last_run
                .lock()
                .expect("last run lockable")
                .as_ref()
                .map(RunId::as_str),
            Some(seed_run.as_str())
        );

        provider_release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !server.session_is_reclaimable(&entry) {
            assert!(Instant::now() < deadline, "seed run did not settle");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(entry);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let watcher_exited = server
                .sessions
                .lock()
                .expect("sessions lockable")
                .get(&session)
                .is_some_and(|entry| Arc::strong_count(entry) == 1);
            if watcher_exited {
                break;
            }
            assert!(Instant::now() < deadline, "completion watcher did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(server);
        drop(runtime);
        std::fs::remove_dir_all(root).unwrap();
    }
}
#[test]
fn durable_extension_finish_failure_returns_uncertain_and_recovers_without_retry() {
    use nxa_extensions::control::ExtensionControl;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    let primary = std::env::temp_dir().join(format!(
        "nxa-durable-finish-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&primary).unwrap();
    std::fs::set_permissions(&primary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let primary = std::fs::canonicalize(primary).unwrap();
    let ledger_dir = primary.join("ledger");
    std::fs::create_dir(&ledger_dir).unwrap();
    std::fs::set_permissions(&ledger_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mock_port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let captured_hits = Arc::clone(&hits);
    let (received, request_seen) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match stream.read_exact(&mut byte) {
                    Ok(()) => head.push(byte[0]),
                    Err(_) => break,
                }
                if head.len() > 65_536 {
                    break;
                }
            }
            let length: usize = String::from_utf8_lossy(&head)
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|value| value.trim().parse().ok())
                })
                .unwrap_or(0);
            let mut body = vec![0u8; length.min(1_048_576)];
            let _ = stream.read_exact(&mut body);
            captured_hits.fetch_add(1, Ordering::SeqCst);
            let _ = received.send(());
            let payload = r#"{"choices":[{"message":{"role":"assistant","content":"mock says hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":2}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let control = Arc::new(ExtensionControl::open(&ledger_dir).unwrap());
    control.set_now(1_000).unwrap();
    let token = control
        .issue(nxa_extensions::control::GrantSpec {
            principal: "planner".into(),
            installation: "a".repeat(64),
            generation: 1,
            project: "default".into(),
            models: vec!["m".into()],
            operations: std::collections::BTreeSet::from([
                nxa_extensions::control::Operation::SessionCreate,
                nxa_extensions::control::Operation::RunSubmit,
                nxa_extensions::control::Operation::RunCancel,
                nxa_extensions::control::Operation::RunSnapshot,
                nxa_extensions::control::Operation::RunObserve,
            ]),
            max_sessions: 1,
            max_runs: 2,
            expires_ms: 100_000,
        })
        .unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let root = primary.join("workspace");
    std::fs::create_dir(&root).unwrap();
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new_with_protocol(
                "mock",
                "Mock",
                AdapterKind::Direct,
                nxa_config::ProtocolKind::ChatCompletions,
                Some(format!("http://127.0.0.1:{mock_port}/v1")),
                CredentialRef::env_var("HOME").expect("credential ref"),
                "mock-model",
            )
            .expect("provider"),
        )
        .expect("provider admits");
    config
        .add_model(ModelEntry::new("m", "mock", "mock-model").expect("model"))
        .expect("model admits");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(config, None);
    server
        .set_tools_mode(ToolsMode::RealFiles { root })
        .expect("tools");
    server.set_auth_token(&"c".repeat(64)).expect("bearer");
    server.set_extension_control(Arc::clone(&control));
    // Exercise storage failure after an external effect. Otherwise the
    // degraded ledger can correctly refuse dispatch before the first call.
    let request_seen = Mutex::new(request_seen);
    server.extension_before_submit_finish = Some(Arc::new(move || {
        request_seen
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .expect("provider received the request before ledger failure");
    }));
    let server = Arc::new(server);

    let created = server.extension_route(
        &extension_test_request(
            "POST",
            "/extensions/v1/sessions",
            &token,
            Some("create-1"),
            r#"{"provider":"mock","model":"m"}"#,
        ),
        &control,
    );
    assert_eq!(created.status, 201);
    let body: Value = serde_json::from_slice(&created.body).unwrap();
    let session = body["session"].as_str().unwrap().to_owned();
    // The submit path commits pending, then the run correlation checkpoint,
    // then the finished response. Fail only the third commit at rename.
    control.fail_write_after_commits(3, 2);
    let path = format!("/extensions/v1/sessions/{session}/runs");
    let submitted = server.extension_route(
        &extension_test_request(
            "POST",
            &path,
            &token,
            Some("submit-fail"),
            r#"{"input":"canary prompt must stay private"}"#,
        ),
        &control,
    );
    assert_eq!(submitted.status, 503);
    let error_text = String::from_utf8_lossy(&submitted.body);
    let endpoint = format!("http://127.0.0.1:{mock_port}");
    let home = std::env::var("HOME").unwrap_or_default();
    let ledger_text = ledger_dir.to_string_lossy().into_owned();
    let scan = |label: &str, text: &str| {
        for canary in [
            token.as_str(),
            "canary prompt must stay private",
            "mock says hi",
            endpoint.as_str(),
            home.as_str(),
            ledger_text.as_str(),
            "credential",
            "endpoint",
        ] {
            assert!(
                canary.is_empty() || !text.contains(canary),
                "{label} leaked a canary"
            );
        }
    };
    scan("error body", &error_text);
    scan(
        "lock file",
        &std::fs::read_to_string(ledger_dir.join("control.lock")).unwrap_or_default(),
    );
    let names: Vec<_> = std::fs::read_dir(&ledger_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        names
            .iter()
            .all(|name| !name.to_string_lossy().starts_with(".receipts-"))
    );
    let scope = nxa_extensions::control::OperationScope {
        principal: "planner".into(),
        installation: "a".repeat(64),
        generation: 1,
    };
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let pending = control.inspect_operation(&scope, "submit-fail").unwrap();
    assert_eq!(
        pending.state,
        nxa_extensions::control::ReceiptInspection::Interrupted
    );
    let inspected = format!("{pending:?}");
    scan("inspection", &inspected);
    let run = pending
        .correlation
        .run
        .clone()
        .expect("run correlation checkpoint survived");
    let weak = Arc::downgrade(&server);
    drop(server);
    let deadline = Instant::now() + Duration::from_secs(5);
    while weak.strong_count() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(weak.strong_count(), 0, "usage watcher released the server");
    drop(runtime);
    drop(control);
    let entries: Vec<_> = std::fs::read_dir(&ledger_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from("receipts.v1.json")]);

    let reopened = ExtensionControl::open(&ledger_dir).unwrap();
    assert_eq!(reopened.now_ms(), 1_000);
    let recovered = reopened.inspect_operation(&scope, "submit-fail").unwrap();
    assert_eq!(
        recovered.state,
        nxa_extensions::control::ReceiptInspection::Interrupted
    );
    assert_eq!(recovered.correlation.run.as_deref(), Some(run.as_str()));
    let ledger = std::fs::read_to_string(ledger_dir.join("receipts.v1.json")).unwrap();
    scan("ledger", &ledger);
    reopened
        .reconcile_operation(
            &scope,
            "submit-fail",
            nxa_extensions::control::ReconcileOutcome::ObservedEffect,
            nxa_extensions::control::OperationCorrelation::default(),
        )
        .unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    drop(reopened);
    std::fs::remove_dir_all(primary).unwrap();
}
