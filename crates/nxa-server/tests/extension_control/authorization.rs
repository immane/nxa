use super::*;

#[test]
fn scoped_profile_resolver_freezes_queued_scope_against_later_denial() {
    use nxa_extensions::profiles::{
        ExternalProfile, ProfileLimits, ProfileSelection, resolve_profile,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    let blocked = Arc::new(AtomicUsize::new(0));
    let gate = Arc::clone(&blocked);
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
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
    let resolver_calls = Arc::new(AtomicUsize::new(0));
    let calls = resolver_calls.clone();
    let allow = Arc::new(AtomicBool::new(true));
    let resolver_allow = allow.clone();
    let host = ProfileLimits {
        read_only: false,
        delegate: false,
        allowed_models: BTreeSet::from(["m".to_owned()]),
        allowed_tools: BTreeSet::new(),
    };
    let caller = host.clone();
    let resolver: Arc<nxa_server::server::ProfileResolver> =
        Arc::new(move |view, profile, model| {
            calls.fetch_add(1, Ordering::SeqCst);
            if !resolver_allow.load(Ordering::SeqCst)
                || profile != "extension"
                || model != "m"
                || !view.models.iter().any(|allowed| allowed == model)
            {
                return None;
            }
            resolve_profile(
                ProfileSelection::External(ExternalProfile {
                    id: profile.to_owned(),
                    read_only: true,
                    delegate: false,
                    tools: Vec::new(),
                    model: Some(model.to_owned()),
                }),
                &host,
                &caller,
                model,
            )
            .ok()
        });
    let (port, _, _) = spawn_with_profiles(Arc::clone(&control), &base, resolver);

    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-profile-queue"),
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
        Some("submit-profile-first"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("first provider reached");
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 1);

    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-profile-scope"),
        Some(r#"{"input":"queued task","delivery":"queue","submission_id":"profile-queue"}"#),
    );
    assert_eq!(status, 202, "{queued}");
    assert_eq!(queued["reply"], "queued");
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 2);

    // The accepted queue scope retains its resolved profile. A later resolver
    // denial must not re-resolve or withdraw the already-queued prompt.
    allow.store(false, Ordering::SeqCst);
    release_tx.send(()).expect("release first provider");
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 2
    }));
    let deadline = Instant::now() + Duration::from_secs(5);
    let queued_run = loop {
        let (status, inbox) =
            bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
        assert_eq!(status, 200, "{inbox}");
        if let Some(run) = inbox["recent"]
            .as_array()
            .expect("recent")
            .iter()
            .find(|entry| entry["id"] == "profile-queue")
            .and_then(|entry| entry["run"].as_str())
        {
            break run.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "queued run did not start: {inbox}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(
        resolver_calls.load(Ordering::SeqCst),
        2,
        "queued run must not re-resolve its frozen profile"
    );
    let queued_receipt = control
        .inspect_operation(
            &OperationScope {
                principal: "planner".into(),
                installation: INSTALLATION.into(),
                generation: 1,
            },
            "queue-profile-scope",
        )
        .expect("queued receipt");
    assert_eq!(
        queued_receipt.state,
        ReceiptInspection::Finished { status: 202 }
    );
    assert_eq!(
        queued_receipt.correlation.run.as_deref(),
        Some(queued_run.as_str()),
        "a queued 202 receipt records its eventually minted run"
    );
    assert_eq!(
        wait_bearer_finalized(port, session, &queued_run)["outcome"],
        "completed"
    );
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 2);
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-profile-scope"),
        Some(r#"{"input":"queued task","delivery":"queue","submission_id":"profile-queue"}"#),
    );
    assert_eq!(status, 202, "{replay}");
    assert_eq!(replay, queued);
    assert_eq!(
        resolver_calls.load(Ordering::SeqCst),
        2,
        "replaying a recorded operation must not resolve a withdrawn profile"
    );

    let (status, denied) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-profile-later-denial"),
        Some(r#"{"input":"later selection"}"#),
    );
    assert_eq!(status, 403, "{denied}");
    assert_eq!(resolver_calls.load(Ordering::SeqCst), 3);
}
#[test]
fn revoking_a_grant_withdraws_its_queued_follow_up() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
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
        Some("create-revoke-queue"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            &token,
            INSTALLATION,
            Some("submit-revoke-1"),
            Some(r#"{"input":"first"}"#),
        )
        .0,
        201
    );
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-revoke"),
        Some(r#"{"input":"must not run","delivery":"queue","submission_id":"queue-revoke"}"#),
    );
    assert_eq!(status, 202, "{queued}");
    assert!(control.revoke(&token));
    release_tx.send(()).expect("release provider");
    let mut last_inbox = Value::Null;
    let withdrawn = wait_until(Duration::from_secs(5), || {
        let (status, inbox) =
            bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
        last_inbox = inbox.clone();
        status == 200 && inbox["items"].as_array().is_some_and(Vec::is_empty)
    });
    assert!(
        withdrawn,
        "queued extension prompt was not withdrawn: {last_inbox}"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    let inspection = control.inspect(&token).expect("revoked inspection");
    assert!(inspection.revoked);
    assert_eq!(inspection.accepted_runs, 2);
}
#[test]
fn separate_activation_and_later_generation_do_not_inherit_authority() {
    let (base, mock) = serve_mock();
    let old_control = Arc::new(ExtensionControl::new());
    old_control.set_now(1_000).unwrap();
    let old = issue_grant(
        &old_control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        1,
        5_000,
    );
    let (port, _, _) = spawn(Arc::clone(&old_control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &old,
        INSTALLATION,
        Some("create-1"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let old_session = created["session"].as_str().expect("session");

    // A fresh activation ledger never accepts a copied token.
    let restarted = Arc::new(ExtensionControl::new());
    restarted.set_now(1_000).unwrap();
    let (restart_port, _, _) = spawn(Arc::clone(&restarted), &base);
    assert_eq!(
        extension_request(
            restart_port,
            "GET",
            "/extensions/v1/capabilities",
            &old,
            INSTALLATION,
            None,
            None,
        )
        .0,
        401
    );

    // Issuing generation 2 requires an explicit new grant and does not confer
    // ownership of generation 1's session.
    let next = issue_grant(
        &old_control,
        "planner",
        "project-1",
        2,
        all_operations(),
        1,
        1,
        5_000,
    );
    let old_session_path = format!("/extensions/v1/sessions/{old_session}/runs");
    assert_eq!(
        extension_request(
            port,
            "POST",
            &old_session_path,
            &next,
            INSTALLATION,
            Some("gen2-submit-old"),
            Some(r#"{"input":"hello"}"#),
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
    let (status, next_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &next,
        INSTALLATION,
        Some("gen2-create"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{next_created}");
    assert_ne!(next_created["session"], json!(old_session));

    // Legacy saved-session restore is not an extension operation and grants no
    // authority on restart.
    assert_eq!(
        extension_request(
            port,
            "POST",
            &format!("/sessions/{old_session}/restore"),
            &next,
            INSTALLATION,
            Some("restore-attempt"),
            Some("{}"),
        )
        .0,
        401
    );
}
#[test]
fn revoked_scoped_observer_drains_runtime_and_unblocks_follow_up_work() {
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
    let mut limits = nxa_config::SettingsProfile::Server.default_limits();
    limits.event_control_capacity = 1;
    let (port, _, _) = spawn_with_limits(Arc::clone(&control), &base, limits);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-drain"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let scoped_runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &scoped_runs,
        &token,
        INSTALLATION,
        Some("submit-drain"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");

    let events_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    write!(
        stream,
        "GET {events_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-nxa-grant: {token}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
    )
    .expect("writes stream request");
    let mut received = Vec::new();
    let mut chunk = [0u8; 1024];
    while !String::from_utf8_lossy(&received).contains("run.started") {
        let count = stream.read(&mut chunk).expect("reads scoped stream");
        assert!(count > 0, "scoped stream closed before run.started");
        received.extend_from_slice(&chunk[..count]);
    }
    assert!(control.revoke(&token));
    release_tx.send(()).expect("release provider");
    let mut tail = Vec::new();
    stream.read_to_end(&mut tail).expect("scoped stream closes");
    let snapshot = wait_bearer_finalized(port, session, run);
    // The provider completed after revocation. Retain the operator's
    // terminal record, but discard the reply before session ingestion.
    assert_eq!(snapshot["outcome"], "refused", "{snapshot}");
    assert!(!String::from_utf8_lossy(&tail).contains("run.finished"));

    // The disconnected observer no longer consumes the runtime channel. The
    // trusted operator must still be able to start follow-up work once the
    // background drain finishes, rather than finding the session stuck busy.
    let legacy_runs = format!("/sessions/{session}/runs");
    let deadline = Instant::now() + Duration::from_secs(5);
    let next_run = loop {
        let (status, next) = bearer_request(
            port,
            "POST",
            &legacy_runs,
            Some(r#"{"input":"follow-up task","mode":"read_only"}"#),
        );
        if status == 201 {
            break next["run"].as_str().expect("run").to_owned();
        }
        assert_eq!(status, 409, "{next}");
        assert!(
            Instant::now() < deadline,
            "session stayed busy after the scoped observer disconnected: {next}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let next_snapshot = wait_bearer_finalized(port, session, &next_run);
    assert_eq!(next_snapshot["outcome"], "completed");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
}
#[test]
fn gated_run_cancel_and_revocation_cut_off_later_snapshot_delivery() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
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
        5_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-1"),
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
        Some("submit-1"),
        Some(r#"{"input":"cancel me"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    let scope = OperationScope {
        principal: "planner".into(),
        installation: INSTALLATION.into(),
        generation: 1,
    };
    let (status, busy) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("busy-1"),
        Some(r#"{"input":"busy"}"#),
    );
    assert_eq!(status, 409, "{busy}");
    let busy_receipt = control.inspect_operation(&scope, "busy-1").unwrap();
    assert_eq!(
        busy_receipt.state,
        ReceiptInspection::Finished { status: 409 }
    );
    assert_eq!(
        busy_receipt.correlation.run, None,
        "a busy refusal must not borrow the active run correlation"
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    let cancel_path = format!("/extensions/v1/sessions/{session}/runs/{run}/cancel");
    for (index, body) in [Some("{bad"), Some(r#"{"unexpected":true}"#), None]
        .into_iter()
        .enumerate()
    {
        let operation = format!("cancel-bad-{index}");
        let (status, response) = extension_request(
            port,
            "POST",
            &cancel_path,
            &token,
            INSTALLATION,
            Some(&operation),
            body,
        );
        assert_eq!(status, 400, "{response}");
        assert!(
            control.inspect_operation(&scope, &operation).is_err(),
            "rejected cancel body must not reserve a receipt"
        );
    }
    let (status, cancelled) = extension_request(
        port,
        "POST",
        &cancel_path,
        &token,
        INSTALLATION,
        Some("cancel-1"),
        Some("{}"),
    );
    assert_eq!(status, 200, "{cancelled}");
    assert_eq!(cancelled["reply"], "accepted");
    assert_eq!(cancelled["run"], run);
    release_tx.send(()).expect("release provider");
    let snapshot = wait_extension_finalized(port, session, &run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "cancelled");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Revocation ends subsequent observation and cancellation; it does not
    // refund or fabricate a new effect.
    assert!(control.revoke(&token));
    let snapshot_path = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    for (status, _) in [
        extension_request(
            port,
            "GET",
            &snapshot_path,
            &token,
            INSTALLATION,
            None,
            None,
        ),
        extension_request(
            port,
            "POST",
            &cancel_path,
            &token,
            INSTALLATION,
            Some("cancel-2"),
            Some("{}"),
        ),
    ] {
        assert_eq!(status, 401);
    }
}
