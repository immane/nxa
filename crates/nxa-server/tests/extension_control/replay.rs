use super::*;

#[cfg(unix)]
#[test]
fn durable_queue_receipt_records_immediately_minted_run_correlation() {
    use std::os::unix::fs::PermissionsExt;

    let raw = temp("durable-queue");
    std::fs::set_permissions(&raw, std::fs::Permissions::from_mode(0o700)).expect("private ledger");
    let directory = std::fs::canonicalize(raw).expect("canonical ledger");
    let control = Arc::new(ExtensionControl::open(&directory).expect("ledger opens"));
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (base, mock) = serve_mock();
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-durable-queue"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-immediate"),
        Some(r#"{"input":"queue immediately","delivery":"queue","submission_id":"queue-now"}"#),
    );
    assert_eq!(status, 201, "{queued}");
    assert_eq!(queued["reply"], "accepted");
    let run = queued["run"].as_str().expect("run");
    let scope = OperationScope {
        principal: "planner".into(),
        installation: INSTALLATION.into(),
        generation: 1,
    };
    let inspected = control
        .inspect_operation(&scope, "queue-immediate")
        .unwrap();
    assert_eq!(inspected.state, ReceiptInspection::Finished { status: 201 });
    assert_eq!(inspected.correlation.session.as_deref(), Some(session));
    assert_eq!(inspected.correlation.run.as_deref(), Some(run));
    let ledger = std::fs::read_to_string(directory.join("receipts.v1.json")).unwrap();
    assert!(ledger.contains(run));
    assert!(!ledger.contains(&token));
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}
#[test]
fn replayed_submission_with_a_new_operation_id_does_not_charge_twice() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-replay"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let queued_body =
        r#"{"input":"same queued task","delivery":"queue","submission_id":"same-submission"}"#;
    let (status, first) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-operation-one"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{first}");
    let run = first["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    // A different extension operation id but the same submission id replays
    // the retained response. It must not consume a second run slot.
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-operation-two"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{replay}");
    assert_eq!(replay, first);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, next) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("next-operation"),
        Some(r#"{"input":"second real task"}"#),
    );
    assert_eq!(status, 201, "{next}");
    let next_run = next["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, next_run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 2);
}
#[test]
fn replayed_submission_succeeds_after_run_quota_is_exhausted() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-exhausted-replay"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let queued_body =
        r#"{"input":"only run slot","delivery":"queue","submission_id":"exhausted-submission"}"#;
    let (status, first) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-one"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{first}");
    let run = first["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-two"),
        Some(queued_body),
    );
    assert_eq!(status, 201, "{replay}");
    assert_eq!(replay, first);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, conflict) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-conflict"),
        Some(
            r#"{"input":"changed input","delivery":"queue","submission_id":"exhausted-submission"}"#,
        ),
    );
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);

    let (status, exhausted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("exhausted-operation-new"),
        Some(r#"{"input":"second real task"}"#),
    );
    assert_eq!(status, 429, "{exhausted}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
}
#[cfg(unix)]
#[test]
fn lost_submit_reply_reconnect_receipt_read_does_not_redispatch() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let owner = issue_grant(
        &control,
        "lost-reply",
        "project-1",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::SessionClose,
        ],
        1,
        1,
        50_000,
    );
    let store_root = temp("lost-reply-store").join("sessions");
    let store = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("session store opens");
    let store = nxa_runtime::SessionStoreHandle::new(Box::new(store));
    let (port, _, _) =
        spawn_with_store_and_bindings(Arc::clone(&control), &base, Some(store.clone()), None);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &owner,
        INSTALLATION,
        Some("create-lost-reply"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session").to_owned();
    let runs = format!("/extensions/v1/sessions/{session}/runs");

    // Send the submit and discard the connection without reading its reply.
    let input = r#"{"input":"lost submit prompt canary"}"#;
    let headers = extension_headers(&owner, INSTALLATION, Some("submit-lost-reply"));
    let mut raw = format!("POST {runs} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n");
    for (name, value) in &headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    raw.push_str(&format!("content-length: {}\r\n\r\n{input}", input.len()));
    let mut lost_reply = TcpStream::connect(("127.0.0.1", port)).expect("lost reply connects");
    lost_reply
        .write_all(raw.as_bytes())
        .expect("lost submit written");

    let scope = OperationScope {
        principal: "lost-reply".into(),
        installation: INSTALLATION.into(),
        generation: 1,
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let inspected = loop {
        if let Ok(inspected) = control.inspect_operation(&scope, "submit-lost-reply") {
            let finished = match &inspected.state {
                ReceiptInspection::Finished { status: 201 } => true,
                ReceiptInspection::Finished { status } => {
                    panic!("lost submit finished with unexpected status {status}");
                }
                _ => false,
            };
            if finished {
                break inspected;
            }
        }
        assert!(
            Instant::now() < deadline,
            "lost submit receipt did not finish"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(lost_reply);
    let lost_run = inspected
        .correlation
        .run
        .as_deref()
        .expect("lost submit correlated its run")
        .to_owned();
    assert_eq!(
        inspected.correlation.session.as_deref(),
        Some(session.as_str())
    );
    let snapshot = wait_bearer_finalized(port, &session, &lost_run);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let close_path = format!("/extensions/v1/sessions/{session}/close");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut closed_session = false;
    for attempt in 0..16 {
        let operation_id = format!("close-lost-reply-{attempt}");
        let (status, closed) = extension_request(
            port,
            "POST",
            &close_path,
            &owner,
            INSTALLATION,
            Some(operation_id.as_str()),
            Some("{}"),
        );
        if status == 200 {
            assert_eq!(closed, json!({"closed": true}));
            closed_session = true;
            break;
        }
        assert_eq!(status, 409, "unexpected close failure: {closed}");
        assert!(
            Instant::now() < deadline,
            "session did not become closeable: {closed}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(closed_session, "session was not closed before reconnect");

    let reader = issue_grant(
        &control,
        "lost-reply",
        "project-1",
        2,
        [Operation::SessionRestore, Operation::ReceiptRead],
        1,
        1,
        50_000,
    );
    let (reconnected, _, _) =
        spawn_with_store_and_bindings(Arc::clone(&control), &base, Some(store), None);
    let restore_path = format!("/extensions/v1/sessions/{session}/restore");
    let (status, raw) = request_bytes(
        reconnected,
        "POST",
        &restore_path,
        &extension_headers(&reader, INSTALLATION, Some("reconnect-restore")),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    assert_eq!(
        parse(&raw),
        json!({
            "session": session.as_str(),
            "restored": true,
            "execution": {"backend": "local", "permission_mode": "strict"},
        }),
        "{}",
        String::from_utf8_lossy(&raw)
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let receipt_path = format!("/extensions/v1/sessions/{session}/receipts/1/submit-lost-reply");
    let (status, raw) = request_bytes(
        reconnected,
        "GET",
        &receipt_path,
        &extension_headers(&reader, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    assert_no_secret(&raw, &reader, INSTALLATION);
    let text = String::from_utf8_lossy(&raw);
    assert!(
        !text.contains(owner.as_str()),
        "old grant was echoed: {text}"
    );
    assert!(!text.contains("lost submit prompt canary"));
    assert!(!text.contains("mock says hi"));
    assert_eq!(
        parse(&raw),
        json!({
            "state": "finished",
            "status": 201,
            "correlation": {"session": session.as_str(), "run": lost_run.as_str()},
        })
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let (status, refused) = extension_request(
        reconnected,
        "POST",
        &runs,
        &owner,
        INSTALLATION,
        Some("old-generation-submit"),
        Some(r#"{"input":"must not dispatch"}"#),
    );
    assert_eq!(status, 401, "{refused}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}
