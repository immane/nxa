use super::*;

#[test]
fn scoped_discovery_reflects_grant_features_and_hides_private_metadata() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let snapshot_only = issue_grant(
        &control,
        "principal-canary",
        "project-1",
        1,
        [Operation::RunSnapshot],
        1,
        1,
        5_000,
    );
    let create_only = issue_grant(
        &control,
        "planner-two",
        "project-2",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunCancel,
        ],
        1,
        1,
        5_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&snapshot_only, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &snapshot_only, INSTALLATION);
    let text = String::from_utf8_lossy(&raw);
    assert!(
        !text.contains("principal-canary"),
        "principal identity leaked: {text}"
    );
    assert!(!text.contains(&base), "provider endpoint leaked: {text}");
    assert!(
        !text.contains("127.0.0.1"),
        "loopback endpoint leaked: {text}"
    );
    let capabilities = parse(&raw);
    assert_eq!(capabilities["features"], json!(["run.snapshot"]));
    assert_eq!(capabilities["models"], json!(["m"]));
    assert_eq!(
        capabilities["limits"],
        json!({"max_sessions": 1, "max_runs": 1, "accepted_runs": 0})
    );
    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities?unknown=1",
        &extension_headers(&snapshot_only, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 400);
    assert_no_secret(&raw, &snapshot_only, INSTALLATION);

    // Operations absent from the grant are rejected at the adapter before any
    // session, run or provider work occurs.
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            &snapshot_only,
            INSTALLATION,
            Some("create-denied"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs",
            &snapshot_only,
            INSTALLATION,
            Some("submit-denied"),
            Some(r#"{"input":"hello"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs/r/cancel",
            &snapshot_only,
            INSTALLATION,
            Some("cancel-denied"),
            Some("{}"),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs",
            &snapshot_only,
            INSTALLATION,
            Some("queue-denied"),
            Some(r#"{"input":"x","delivery":"queue","submission_id":"q"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/runs",
            &snapshot_only,
            INSTALLATION,
            Some("steer-denied"),
            Some(r#"{"input":"x","delivery":"steer","submission_id":"s","run":"r"}"#),
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/restore",
            &snapshot_only,
            INSTALLATION,
            Some("restore-denied"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        403
    );

    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&create_only, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &create_only, INSTALLATION);
    assert_eq!(
        parse(&raw)["features"],
        json!(["session.create", "run.submit", "run.cancel"])
    );
    assert_eq!(
        extension_request(
            port,
            "GET",
            "/extensions/v1/sessions/s/snapshot?run=r",
            &create_only,
            INSTALLATION,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
}
#[test]
fn scoped_adapter_matrix_parity_and_credential_boundaries() {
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
        2,
        1_500,
    );
    let second = issue_grant(
        &control,
        "planner-two",
        "project-2",
        1,
        all_operations(),
        1,
        2,
        1_500,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let other = (second.as_str(), INSTALLATION);

    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(first.as_str(), INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert_no_secret(&raw, &first, INSTALLATION);
    let capabilities = parse(&raw);
    assert_eq!(
        capabilities
            .as_object()
            .expect("object")
            .keys()
            .collect::<Vec<_>>(),
        [
            "epoch",
            "features",
            "limits",
            "models",
            "protocol",
            "read_only"
        ]
    );
    assert_eq!(capabilities["protocol"]["min"], 1);
    assert_eq!(capabilities["protocol"]["max"], 1);
    assert!(
        capabilities["features"]
            .as_array()
            .expect("features")
            .contains(&json!("run.submit"))
    );
    assert_eq!(capabilities["read_only"], true);
    assert_eq!(capabilities["epoch"], 1);

    // Missing, copied or bearer credentials and unsupported escalation never
    // reach a runtime or leak a diagnostic containing either credential.
    let missing = extension_request(
        port,
        "GET",
        "/extensions/v1/capabilities",
        "",
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(missing.0, 401);
    let wrong = extension_request(
        port,
        "GET",
        "/extensions/v1/capabilities",
        first.as_str(),
        OTHER_INSTALLATION,
        None,
        None,
    );
    assert_eq!(wrong.0, 401);
    {
        let mut headers = extension_headers(first.as_str(), INSTALLATION, None);
        headers.push(("authorization".to_owned(), format!("Bearer {BEARER}")));
        let (status, raw) =
            request_bytes(port, "GET", "/extensions/v1/capabilities", &headers, None);
        assert_eq!(status, 403);
        assert_no_secret(&raw, &first, INSTALLATION);
    }
    let duplicate_header = send_with_headers(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &[
            ("x-nxa-grant".to_owned(), first.clone()),
            ("x-nxa-grant".to_owned(), second.clone()),
            ("x-nxa-installation".to_owned(), INSTALLATION.to_owned()),
        ],
        None,
    );
    assert_eq!(duplicate_header.0, 400);
    let wrong_host = round_trip(
        port,
        &format!(
            "GET /extensions/v1/capabilities HTTP/1.1\r\nhost: evil.test:{port}\r\nx-nxa-grant: {first}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
        ),
    );
    assert_eq!(wrong_host.0, 403);
    assert_no_secret(&wrong_host.1, &first, INSTALLATION);

    // Unsupported routes, approval attempts and admin routes are not reachable
    // through the scoped adapter.
    let approve = "/extensions/v1/sessions/s/runs/r/approve";
    assert_eq!(
        extension_request(
            port,
            "POST",
            approve,
            first.as_str(),
            INSTALLATION,
            Some("op-approve"),
            Some("{}"),
        )
        .0,
        404
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions/s/restore",
            first.as_str(),
            INSTALLATION,
            Some("op-restore"),
            Some("{}"),
        )
        .0,
        400
    );
    let admin_headers = extension_headers(first.as_str(), INSTALLATION, Some("op-admin"));
    let (status, raw) = request_bytes(
        port,
        "POST",
        "/config/providers",
        &admin_headers,
        Some("{}"),
    );
    assert_eq!(status, 401);
    assert_no_secret(&raw, &first, INSTALLATION);
    let (status, _) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        None,
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 400, "mutation requires an operation identity");

    // Allowed model intersection and closed create shape are checked before a
    // session can be constructed.
    for body in [
        r#"{"provider":"mock","model":"other"}"#,
        r#"{"provider":"other","model":"m"}"#,
        r#"{"provider":"mock","model":"m","project":"project-2"}"#,
        r#"{"provider":"mock","model":"m","delegation":true}"#,
        r#"{"provider":"mock"}"#,
        r#"{"provider":"mock","provider":"mock","model":"m"}"#,
        "{\"provider\":\"mock\",\"model\":\"m\"} trailing",
    ] {
        let (status, response) = extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-denied"),
            Some(body),
        );
        assert!(matches!(status, 400 | 403), "{status} {response}");
        assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
    }
    let (status, _) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions?unknown=1",
        first.as_str(),
        INSTALLATION,
        Some("create-query"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 400, "closed mutation routes reject query strings");
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let (status, replay) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(replay, created);
    let (status, reordered) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        first.as_str(),
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"model":"m","provider":"mock"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(reordered, created, "normalized digest ignores key order");
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-1"),
            Some(r#"{"provider":"mock","model":"other"}"#),
        )
        .0,
        403,
        "disallowed model is refused before receipt lookup"
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-1"),
            Some(r#"{"provider":"other","model":"m"}"#),
        )
        .0,
        409,
        "changed allowed request conflicts with the retained key"
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            "/extensions/v1/sessions",
            first.as_str(),
            INSTALLATION,
            Some("create-2"),
            Some(r#"{"provider":"mock","model":"m"}"#),
        )
        .0,
        429,
        "session quota is consumed once per accepted session"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);

    let runs = format!("/extensions/v1/sessions/{session}/runs");
    // The closed submit, queue and steer shapes deny mode, model, attachment,
    // Helper, approval and delivery elevation before dispatch.
    for body in [
        r#"{"input":"hi","mode":"auto"}"#,
        r#"{"input":"hi","delivery":"queue"}"#,
        r#"{"input":"hi","delivery":"steer","run":"r"}"#,
        r#"{"input":"hi","delivery":"steer","submission_id":"s1"}"#,
        r#"{"input":"hi","delivery":"other"}"#,
        r#"{"input":"hi","delivery":"queue","submission_id":"q1","model":"other"}"#,
        r#"{"input":"hi","model":"other"}"#,
        r#"{"input":"hi","provider":"mock"}"#,
        r#"{"input":"hi","allow_helper_edits":true}"#,
        r#"{"input":"hi","attachment_id":"attached"}"#,
        r#"{"input":"hi","approval":"a","call":"c"}"#,
        r#"{"input":"hi","profile":123}"#,
    ] {
        let (status, response) = extension_request(
            port,
            "POST",
            &runs,
            first.as_str(),
            INSTALLATION,
            Some("bad-elevation"),
            Some(body),
        );
        assert_eq!(status, 400, "{response}");
        assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
    }
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-1"),
        Some(r#"{"input":"hello"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-1"),
        Some(r#"{"input":"hello"}"#),
    );
    assert_eq!(status, 201);
    assert_eq!(replay, submitted);
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            first.as_str(),
            INSTALLATION,
            Some("submit-1"),
            Some(r#"{"input":"changed"}"#),
        )
        .0,
        409
    );
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 1
    }));
    let extension_snapshot =
        wait_extension_finalized(port, session, run, first.as_str(), INSTALLATION);
    assert_eq!(extension_snapshot["lifecycle"], "finalized");
    assert_eq!(extension_snapshot["outcome"], "completed");
    assert_eq!(extension_snapshot["content_truncated"], false);
    assert_eq!(extension_snapshot["pending_approvals"], json!([]));
    assert_eq!(extension_snapshot["known_outcomes"], json!([]));

    // Compare the scoped read-only run with an equivalent trusted bearer run.
    let (status, trusted) = bearer_request(
        port,
        "POST",
        "/sessions",
        Some(r#"{"provider":"mock","model":"m","project":"project-1"}"#),
    );
    assert_eq!(status, 201, "legacy bearer creation remains available");
    let trusted_session = trusted["session"].as_str().expect("trusted session");
    let trusted_runs = format!("/sessions/{trusted_session}/runs");
    let (status, trusted_submit) = bearer_request(
        port,
        "POST",
        &trusted_runs,
        Some(r#"{"input":"hello","mode":"read_only"}"#),
    );
    assert_eq!(status, 201, "legacy read-only submit remains available");
    let trusted_run = trusted_submit["run"].as_str().expect("trusted run");
    let trusted_snapshot = wait_bearer_finalized(port, trusted_session, trusted_run);
    assert_eq!(
        trusted_snapshot["lifecycle"],
        extension_snapshot["lifecycle"]
    );
    assert_eq!(trusted_snapshot["outcome"], extension_snapshot["outcome"]);
    assert_eq!(
        (trusted_snapshot["pending_approvals"] == json!([])),
        (extension_snapshot["pending_approvals"] == json!([]))
    );
    assert_eq!(
        trusted_snapshot["content_truncated"],
        extension_snapshot["content_truncated"]
    );
    assert_eq!(
        trusted_snapshot["known_outcomes"],
        extension_snapshot["known_outcomes"]
    );
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 2
    }));

    // A second admitted run consumes the remaining quota; a third request is
    // refused before runtime admission and creates no provider call.
    let (status, second_submit) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-2"),
        Some(r#"{"input":"second"}"#),
    );
    assert_eq!(status, 201, "{second_submit}");
    let second_run = second_submit["run"].as_str().expect("second run");
    let second_snapshot =
        wait_extension_finalized(port, session, second_run, first.as_str(), INSTALLATION);
    assert_eq!(second_snapshot["outcome"], "completed");
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 3
    }));
    let (status, exhausted) = extension_request(
        port,
        "POST",
        &runs,
        first.as_str(),
        INSTALLATION,
        Some("submit-3"),
        Some(r#"{"input":"third"}"#),
    );
    assert_eq!(status, 429, "{exhausted}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 3);

    // A second principal in project-2 owns its own session but cannot inspect
    // or cancel project-1's similar session and run identities.
    let (status, other_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        other.0,
        other.1,
        Some("other-create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{other_created}");
    let other_session = other_created["session"].as_str().expect("other session");
    assert_ne!(other_session, session);
    let snap_path = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    let cancel_path = format!("/extensions/v1/sessions/{session}/runs/{run}/cancel");
    let (status, foreign_snap) =
        extension_request(port, "GET", &snap_path, other.0, other.1, None, Some(""));
    assert_eq!(status, 403, "{foreign_snap}");
    let (status, foreign_cancel) = extension_request(
        port,
        "POST",
        &cancel_path,
        other.0,
        other.1,
        Some("other-cancel-1"),
        Some("{}"),
    );
    assert_eq!(status, 403, "{foreign_cancel}");
    assert_eq!(
        extension_request(
            port,
            "GET",
            &format!("/extensions/v1/sessions/{session}/snapshot?run={second_run}"),
            other.0,
            other.1,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 3);
    let second_snap_path = format!("/extensions/v1/sessions/{session}/snapshot?run={second_run}");
    let (status, own) = extension_request(
        port,
        "GET",
        &second_snap_path,
        first.as_str(),
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(own, second_snapshot);

    // Exact expiry denies the whole scope, including retained receipt replay.
    control.set_now(1_500).unwrap();
    assert_eq!(
        extension_request(
            port,
            "GET",
            "/extensions/v1/capabilities",
            first.as_str(),
            INSTALLATION,
            None,
            None,
        )
        .0,
        403
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            first.as_str(),
            INSTALLATION,
            Some("submit-1"),
            Some(r#"{"input":"hello"}"#),
        )
        .0,
        403
    );
    control.set_now(1_000).unwrap();

    // Revocation invalidates all subsequent operations and never echoes the
    // revoked token or installation in an error body.
    assert!(control.revoke(&first));
    for (status, raw) in [
        {
            let (status, bytes) = request_bytes(
                port,
                "GET",
                "/extensions/v1/capabilities",
                &extension_headers(first.as_str(), INSTALLATION, None),
                None,
            );
            (status, bytes)
        },
        {
            let (status, bytes) = request_bytes(
                port,
                "POST",
                &runs,
                &extension_headers(first.as_str(), INSTALLATION, Some("submit-1")),
                Some(r#"{"input":"hello"}"#),
            );
            (status, bytes)
        },
        {
            let (status, bytes) = request_bytes(
                port,
                "GET",
                &snap_path,
                &extension_headers(first.as_str(), INSTALLATION, None),
                None,
            );
            (status, bytes)
        },
    ] {
        assert_eq!(status, 401);
        assert_no_secret(&raw, &first, INSTALLATION);
    }
    assert_eq!(mock.hits.load(Ordering::SeqCst), 3);
}
