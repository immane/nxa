use super::*;

#[test]
fn two_scoped_clients_and_a_legacy_peer_coexist_without_cross_access() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let first = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        50_000,
    );
    let second = control
        .issue(GrantSpec {
            principal: "planner-two".into(),
            installation: OTHER_INSTALLATION.into(),
            generation: 1,
            project: "project-2".into(),
            models: vec!["m".into()],
            operations: all_operations().into_iter().collect(),
            max_sessions: 1,
            max_runs: 1,
            expires_ms: 50_000,
        })
        .expect("second grant issues");
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    let (status, legacy_created) = bearer_request(
        port,
        "POST",
        "/sessions",
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{legacy_created}");
    let legacy_session = legacy_created["session"].as_str().expect("legacy session");
    let (status, legacy_submitted) = bearer_request(
        port,
        "POST",
        &format!("/sessions/{legacy_session}/runs"),
        Some(r#"{"input":"legacy task","mode":"read_only"}"#),
    );
    assert_eq!(status, 201, "{legacy_submitted}");
    let legacy_run = legacy_submitted["run"].as_str().expect("legacy run");
    let legacy_snapshot = wait_bearer_finalized(port, legacy_session, legacy_run);
    assert_eq!(legacy_snapshot["outcome"], "completed");

    // Recreate two independently owned scoped sessions and run them while the
    // legacy peer remains active on the same server.
    let (status, first_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &first,
        INSTALLATION,
        Some("create-first-run"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{first_created}");
    let session_a = first_created["session"].as_str().expect("session a");
    let (status, second_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &second,
        OTHER_INSTALLATION,
        Some("create-second-run"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{second_created}");
    let session_b = second_created["session"].as_str().expect("session b");
    let (status, first_submitted) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session_a}/runs"),
        &first,
        INSTALLATION,
        Some("submit-first"),
        Some(r#"{"input":"first client"}"#),
    );
    assert_eq!(status, 201, "{first_submitted}");
    let run_a = first_submitted["run"].as_str().expect("run a");
    let (status, second_submitted) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session_b}/runs"),
        &second,
        OTHER_INSTALLATION,
        Some("submit-second"),
        Some(r#"{"input":"second client"}"#),
    );
    assert_eq!(status, 201, "{second_submitted}");
    let run_b = second_submitted["run"].as_str().expect("run b");
    assert_eq!(
        wait_extension_finalized(port, session_a, run_a, &first, INSTALLATION)["outcome"],
        "completed"
    );
    assert_eq!(
        wait_extension_finalized(port, session_b, run_b, &second, OTHER_INSTALLATION)["outcome"],
        "completed"
    );
    assert_eq!(
        wait_bearer_finalized(port, session_a, run_a)["outcome"],
        "completed"
    );

    // Neither scoped client can inspect, cancel or observe the other, and
    // discovery never exposes a foreign project.
    let foreign_snapshot = format!("/extensions/v1/sessions/{session_b}/snapshot?run={run_b}");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &foreign_snapshot,
        &extension_headers(&first, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &first, INSTALLATION);
    let foreign_events = format!("/extensions/v1/sessions/{session_b}/runs/{run_b}/events");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &foreign_events,
        &extension_headers(&first, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &first, INSTALLATION);
    assert_eq!(
        extension_request(
            port,
            "POST",
            &format!("/extensions/v1/sessions/{session_a}/runs/{run_a}/cancel"),
            &second,
            OTHER_INSTALLATION,
            Some("foreign-cancel"),
            Some("{}"),
        )
        .0,
        403
    );
    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&second, OTHER_INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &second, OTHER_INSTALLATION);
    assert!(!String::from_utf8_lossy(&raw).contains("first client"));
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 3
    }));
}
#[test]
fn manually_started_scoped_queue_preserves_extension_run_ownership() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Arc::clone(&calls);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        if gate.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
        }
        false
    });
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
        Some("create-manual-start"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-manual-start"),
        Some(r#"{"input":"cancelled first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let first = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-manual-start"),
        Some(
            r#"{"input":"operator-started task","delivery":"queue","submission_id":"manual-start"}"#,
        ),
    );
    assert_eq!(status, 202, "{queued}");
    let cancel_path = format!("/extensions/v1/sessions/{session}/runs/{first}/cancel");
    assert_eq!(
        extension_request(
            port,
            "POST",
            &cancel_path,
            &token,
            INSTALLATION,
            Some("cancel-manual-first"),
            Some("{}"),
        )
        .0,
        200
    );
    release_tx.send(()).expect("release provider");
    let snapshot = wait_extension_finalized(port, session, &first, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "cancelled");
    let paused = wait_until(Duration::from_secs(5), || {
        let (status, inbox) =
            bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
        status == 200 && inbox["paused"].is_string()
    });
    assert!(
        paused,
        "cancelled first run must pause automatic queue draining"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let (status, started) = bearer_request(
        port,
        "POST",
        &format!("/sessions/{session}/inbox/manual-start/start"),
        Some("{}"),
    );
    assert_eq!(status, 201, "{started}");
    let manual = started["run"].as_str().expect("manual run");
    assert_ne!(manual, first);
    let snapshot = wait_extension_finalized(port, session, manual, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 2);
    assert!(control.revoke(&token));
    let (status, refused) = extension_request(
        port,
        "GET",
        &format!("/extensions/v1/sessions/{session}/snapshot?run={manual}"),
        &token,
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 401, "{refused}");
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn extension_owned_development_session_has_no_task_views() {
    let (base, _mock) = serve_mock();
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
    let (port, _, _) = spawn_development(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-tasks"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let tasks = format!("/sessions/{session}/tasks");
    assert_eq!(bearer_request(port, "GET", &tasks, None).0, 403);
    assert_eq!(
        bearer_request(
            port,
            "GET",
            &format!("{tasks}/t1/output?stream=stdout&offset=0"),
            None
        )
        .0,
        403
    );
    assert_eq!(
        bearer_request(port, "POST", &format!("{tasks}/t1/stop"), Some("{}")).0,
        403
    );
}
#[test]
fn scoped_session_listing_and_close_do_not_cross_principals() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let operations = [
        Operation::SessionCreate,
        Operation::SessionList,
        Operation::SessionInspect,
        Operation::SessionClose,
    ];
    let owner = issue_grant(&control, "owner", "project-1", 1, operations, 1, 1, 50_000);
    let other = issue_grant(&control, "other", "project-1", 1, operations, 1, 1, 50_000);
    let (port, _, _) = spawn(control, &base);
    let path = "/extensions/v1/sessions";
    let (status, created) = extension_request(
        port,
        "POST",
        path,
        &owner,
        INSTALLATION,
        Some("create"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().unwrap();
    let inspect = format!("{path}/{session}");
    let close = format!("{inspect}/close");
    let get = |path: &str, token: &str| {
        extension_request(port, "GET", path, token, INSTALLATION, None, None)
    };
    let end = |token: &str| {
        extension_request(
            port,
            "POST",
            &close,
            token,
            INSTALLATION,
            Some("close"),
            Some("{}"),
        )
    };
    assert_eq!(get(path, &owner).1, json!({"sessions":[session]}));
    assert_eq!(get(path, &other).1, json!({"sessions":[]}));
    assert_eq!(get(&inspect, &other).0, 403);
    assert_eq!(end(&other).0, 403);
    let inspected = get(&inspect, &owner).1;
    assert_eq!(inspected["read_only"], true);
    assert_eq!(
        created["execution"],
        json!({"backend":"local", "permission_mode":"strict"})
    );
    assert_eq!(inspected["execution"], created["execution"]);
    assert_eq!(end(&owner), (200, json!({"closed":true})));
    assert_eq!(
        end(&owner).0,
        403,
        "closed target no longer belongs to this grant"
    );
    let (status, _) = extension_request(
        port,
        "POST",
        path,
        &owner,
        INSTALLATION,
        Some("create"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(
        status, 403,
        "creation replay must not return a closed session"
    );
    assert_eq!(get(path, &owner).1, json!({"sessions":[]}));
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
}
#[test]
fn scoped_receipt_lookup_is_separately_authorized_and_disclosure_safe() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let reader = issue_grant(
        &control,
        "receipt-planner",
        "project-1",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::ReceiptRead,
        ],
        1,
        1,
        50_000,
    );
    let no_read = issue_grant(
        &control,
        "receipt-no-read",
        "project-1",
        1,
        [Operation::SessionCreate, Operation::RunSubmit],
        1,
        1,
        50_000,
    );
    let foreign = issue_grant(
        &control,
        "receipt-foreign",
        "project-2",
        1,
        [Operation::ReceiptRead],
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &reader,
        INSTALLATION,
        Some("create-receipt-reader"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session").to_owned();
    let (status, submitted) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session}/runs"),
        &reader,
        INSTALLATION,
        Some("submit-receipt"),
        Some(r#"{"input":"private prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run").to_owned();
    let snapshot = wait_bearer_finalized(port, &session, &run);
    assert_eq!(snapshot["outcome"], "completed");
    let hits = mock.hits.load(Ordering::SeqCst);

    let receipt_path = format!("/extensions/v1/sessions/{session}/receipts/1/submit-receipt");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &receipt_path,
        &extension_headers(&reader, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&raw));
    assert_no_secret(&raw, &reader, INSTALLATION);
    let text = String::from_utf8_lossy(&raw);
    assert!(!text.contains("private prompt canary"));
    assert!(!text.contains("mock says hi"));
    assert_eq!(
        parse(&raw),
        json!({
            "state": "finished",
            "status": 201,
            "correlation": {"session": session, "run": run},
        })
    );
    assert_eq!(
        mock.hits.load(Ordering::SeqCst),
        hits,
        "receipt lookup must not dispatch"
    );

    // The same session ID and path are refused when the reader lacks the
    // separate operation, the grant owns another session, or is another subject.
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &no_read,
        INSTALLATION,
        Some("create-receipt-no-read"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let unread_session = created["session"].as_str().expect("session");
    let unread_path =
        format!("/extensions/v1/sessions/{unread_session}/receipts/1/create-receipt-no-read");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &unread_path,
        &extension_headers(&no_read, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &no_read, INSTALLATION);
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &receipt_path,
            &extension_headers(&foreign, INSTALLATION, None),
            None,
        )
        .0,
        403
    );
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &receipt_path,
            &extension_headers(&reader, OTHER_INSTALLATION, None),
            None,
        )
        .0,
        401
    );

    // Query parameters, non-canonical generations and unknown operations are
    // refused without touching the receipt or redispatching the run.
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &format!("{receipt_path}?cursor=0"),
            &extension_headers(&reader, INSTALLATION, None),
            None,
        )
        .0,
        400
    );
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &format!("/extensions/v1/sessions/{session}/receipts/01/submit-receipt"),
            &extension_headers(&reader, INSTALLATION, None),
            None,
        )
        .0,
        400
    );
    assert_eq!(
        request_bytes(
            port,
            "GET",
            &format!("/extensions/v1/sessions/{session}/receipts/1/missing-receipt"),
            &extension_headers(&reader, INSTALLATION, None),
            None,
        )
        .0,
        409
    );
    let mut bearer_headers = extension_headers(&reader, INSTALLATION, None);
    bearer_headers.push(("authorization".to_owned(), format!("Bearer {BEARER}")));
    assert_eq!(
        request_bytes(port, "GET", &receipt_path, &bearer_headers, None).0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), hits);
}
