use super::*;

#[test]
fn scoped_observation_streams_allowlisted_events_and_requires_feature() {
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let observer = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        2,
        50_000,
    );
    let no_observe = issue_grant(
        &control,
        "planner-two",
        "project-2",
        1,
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunCancel,
            Operation::RunSnapshot,
        ],
        1,
        1,
        50_000,
    );
    let (port, _, _) = spawn(Arc::clone(&control), &base);

    // A grant without `run.observe` advertises no such feature and cannot
    // attach to the event stream, even for its own live session.
    let (status, raw) = request_bytes(
        port,
        "GET",
        "/extensions/v1/capabilities",
        &extension_headers(&no_observe, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        !parse(&raw)["features"]
            .as_array()
            .expect("features")
            .contains(&json!("run.observe"))
    );
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &no_observe,
        INSTALLATION,
        Some("create-limited"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let limited_session = created["session"].as_str().expect("session");
    let limited_runs = format!("/extensions/v1/sessions/{limited_session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &limited_runs,
        &no_observe,
        INSTALLATION,
        Some("submit-limited"),
        Some(r#"{"input":"private prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let limited_run = submitted["run"].as_str().expect("run");
    let limited_events =
        format!("/extensions/v1/sessions/{limited_session}/runs/{limited_run}/events");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &limited_events,
        &extension_headers(&no_observe, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &no_observe, INSTALLATION);

    // Another grant cannot observe a session it does not own even with the
    // feature present.
    let (status, raw) = request_bytes(
        port,
        "GET",
        &limited_events,
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 403);
    assert_no_secret(&raw, &observer, INSTALLATION);

    // The owning grant receives only allowlisted projected events with
    // contiguous cursors and a terminal event; raw prompt and model text are
    // absent.
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &observer,
        INSTALLATION,
        Some("create-observer"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &observer,
        INSTALLATION,
        Some("submit-observer"),
        Some(r#"{"input":"private prompt canary"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let events_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    let (status, body) = request_bytes(
        port,
        "GET",
        &events_path,
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_no_secret(&body, &observer, INSTALLATION);
    let text = String::from_utf8_lossy(&body);
    assert!(!text.contains("private prompt canary"));
    assert!(!text.contains("mock says hi"));
    let events = sse_events(&body);
    assert!(events.len() >= 2, "{text}");
    assert_eq!(events[0]["kind"], "run.started");
    assert_eq!(events[0]["cursor"], 0);
    assert_eq!(events[0]["epoch"], 1);
    assert_eq!(events[0]["session"], session);
    assert_eq!(events[0]["run"], run);
    let terminal = events.last().expect("terminal");
    assert_eq!(terminal["kind"], "run.finished");
    assert_eq!(terminal["terminal"], true);
    assert_eq!(terminal["detail"]["outcome"], "completed");
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["cursor"], index);
        assert_eq!(event["session"], session);
        assert_eq!(event["run"], run);
        assert!(
            matches!(
                event["kind"].as_str(),
                Some(
                    "run.started"
                        | "usage.updated"
                        | "context.reduced"
                        | "approval.required"
                        | "run.finished"
                )
            ),
            "unexpected projection kind {event}"
        );
        assert_eq!(event["terminal"], index + 1 == events.len());
    }

    // A consumed run cannot be observed a second time by either interface;
    // the refusal is explicit instead of an indefinite stream.
    let (status, raw) = request_bytes(
        port,
        "GET",
        &events_path,
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 409);
    assert_no_secret(&raw, &observer, INSTALLATION);
    let legacy_events = format!("/sessions/{session}/runs/{run}/events");
    let (status, raw) = request_bytes(
        port,
        "GET",
        &legacy_events,
        &[("authorization".to_owned(), format!("Bearer {BEARER}"))],
        None,
    );
    assert_eq!(status, 409);
    assert_no_secret(&raw, &observer, INSTALLATION);

    // Query ambiguity, operator bearer credentials and unknown runs are
    // refused without echoing secrets.
    let (status, _) = request_bytes(
        port,
        "GET",
        &format!("{events_path}?cursor=0"),
        &extension_headers(&observer, INSTALLATION, None),
        None,
    );
    assert_eq!(status, 400);
    let mut bearer_headers = extension_headers(&observer, INSTALLATION, None);
    bearer_headers.push(("authorization".to_owned(), format!("Bearer {BEARER}")));
    let (status, raw) = request_bytes(port, "GET", &events_path, &bearer_headers, None);
    assert_eq!(status, 403);
    assert_no_secret(&raw, &observer, INSTALLATION);
    let missing = format!("/extensions/v1/sessions/{session}/runs/missing-run/events");
    assert_eq!(
        extension_request(port, "GET", &missing, &observer, INSTALLATION, None, None,).0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
}
#[test]
fn scoped_observation_stops_after_revocation_before_terminal_delivery() {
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
        Some("create-revoke"),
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
        Some("submit-revoke"),
        Some(r#"{"input":"gated prompt canary"}"#),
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
    let request = format!(
        "GET {events_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-nxa-grant: {token}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).expect("writes");
    let mut received = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let count = stream.read(&mut chunk).expect("reads stream");
        assert!(count > 0, "stream closed before run.started");
        received.extend_from_slice(&chunk[..count]);
        if String::from_utf8_lossy(&received).contains("run.started") {
            break;
        }
    }
    let received_text = String::from_utf8_lossy(&received);
    assert!(received_text.contains("200 OK"), "{received_text}");
    assert!(received_text.contains("run.started"), "{received_text}");
    assert!(!received_text.contains("mock says hi"));
    assert!(!received_text.contains("gated prompt canary"));
    assert!(control.revoke(&token));
    release_tx.send(()).expect("release provider");
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => received.extend_from_slice(&chunk[..count]),
            Err(error) => panic!("stream failed after revoke: {error}"),
        }
    }
    let final_text = String::from_utf8_lossy(&received);
    assert!(
        !final_text.contains("run.finished"),
        "terminal delivered after revocation: {final_text}"
    );
    assert!(!final_text.contains("mock says hi"));
    assert!(!final_text.contains("gated prompt canary"));
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}
#[test]
fn scoped_queue_steer_usage_and_revocation_match_legacy_effects() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let blocked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        if blocked.fetch_add(1, Ordering::SeqCst) == 0 {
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
        Some("create-motion"),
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
        Some("submit-first"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let first_run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Steering is accepted only through its advertised operation and does
    // not spend a second run slot or dispatch provider work.
    let steer_body = format!(
        r#"{{"input":"steer now","delivery":"steer","submission_id":"steer-1","run":"{first_run}"}}"#
    );
    let (status, steering) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("steer-op"),
        Some(&steer_body),
    );
    assert_eq!(status, 202, "{steering}");
    assert_eq!(steering["reply"], "steering");
    assert_eq!(steering["id"], "steer-1");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Queue delivery reserves the second run slot immediately and replays
    // the retained response for the same operation id.
    let queue_body = r#"{"input":"queued task","delivery":"queue","submission_id":"queue-1"}"#;
    let (status, queued) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-op"),
        Some(queue_body),
    );
    assert_eq!(status, 202, "{queued}");
    assert_eq!(queued["reply"], "queued");
    assert_eq!(queued["id"], "queue-1");
    let (status, replay) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-op"),
        Some(queue_body),
    );
    assert_eq!(status, 202);
    assert_eq!(replay, queued);
    let (status, alias) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("queue-op-alias"),
        Some(queue_body),
    );
    assert_eq!(
        status, 409,
        "a different operation identity must not alias a queued submission: {alias}"
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            &token,
            INSTALLATION,
            Some("queue-op"),
            Some(r#"{"input":"changed","delivery":"queue","submission_id":"queue-1"}"#),
        )
        .0,
        409
    );
    assert_eq!(
        extension_request(
            port,
            "POST",
            &runs,
            &token,
            INSTALLATION,
            Some("submit-third"),
            Some(r#"{"input":"third"}"#),
        )
        .0,
        429
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Attach the projected observation stream while the first run is still
    // active, before releasing the provider and before later runs can replace
    // Runtime's single retained snapshot.
    let events_path = format!("/extensions/v1/sessions/{session}/runs/{first_run}/events");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let raw_request = format!(
        "GET {events_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-nxa-grant: {token}\r\nx-nxa-installation: {INSTALLATION}\r\n\r\n"
    );
    stream.write_all(raw_request.as_bytes()).expect("writes");
    let mut received = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let count = stream.read(&mut chunk).expect("reads stream");
        assert!(count > 0, "stream closed before run.started");
        received.extend_from_slice(&chunk[..count]);
        if String::from_utf8_lossy(&received).contains("run.started") {
            break;
        }
    }
    assert!(String::from_utf8_lossy(&received).contains("200 OK"));
    release_tx.send(()).expect("release provider");
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => received.extend_from_slice(&chunk[..count]),
            Err(error) => panic!("observation stream failed: {error}"),
        }
    }
    let separator = received
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("SSE headers");
    let events = sse_events(&received[separator + 4..]);
    let usage = events
        .iter()
        .find(|event| event["kind"] == "usage.updated")
        .expect("usage observation");
    assert!(matches!(
        usage["detail"]["finality"].as_str(),
        Some("provisional" | "final")
    ));
    assert!(usage["detail"].get("input").is_some());
    assert!(usage["detail"].get("output").is_some());
    assert_eq!(events.last().expect("terminal")["kind"], "run.finished");
    assert_eq!(
        events.last().expect("terminal")["detail"]["outcome"],
        "completed"
    );

    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 2
    }));
    // A trusted old peer can still observe the session inbox and the queued
    // follow-up's terminal snapshot. An unconsumed scoped steer expires and
    // never creates a writable/unquotaed follow-up run.
    let (status, inbox) = bearer_request(port, "GET", &format!("/sessions/{session}/inbox"), None);
    assert_eq!(status, 200, "{inbox}");
    let recent = inbox["recent"].as_array().expect("recent");
    assert!(
        recent.iter().all(|entry| entry["id"] != "steer-1"),
        "unconsumed steer must not start: {inbox}"
    );
    let queued_run = recent
        .iter()
        .find(|entry| entry["id"] == "queue-1")
        .and_then(|entry| entry["run"].as_str())
        .expect("queued follow-up started")
        .to_owned();
    let latest = wait_bearer_finalized(port, session, &queued_run);
    assert_eq!(latest["outcome"], "completed");
}
#[test]
fn scoped_observation_preserves_legacy_retained_reconnect_state() {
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
        Some("create-legacy-reconnect"),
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
        Some("submit-legacy-reconnect"),
        Some(r#"{"input":"legacy stream"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let legacy_path = format!("/sessions/{session}/runs/{run}/events");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let request = format!(
        "GET {legacy_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {BEARER}\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).expect("writes");
    // Stop inside the first frame. Closing with unread bytes resets the
    // connection; a clean FIN can let the server write the terminal event
    // successfully before noticing that the legacy reader has gone away.
    let mut received = Vec::new();
    let mut byte = [0u8; 1];
    while !received.ends_with(b"run-started") {
        assert!(received.len() < 4096, "missing run-started in first frame");
        stream.read_exact(&mut byte).expect("reads legacy stream");
        received.push(byte[0]);
    }
    assert_eq!(stream.peek(&mut byte).expect("unread frame suffix"), 1);
    drop(stream);
    release_tx.send(()).expect("release provider");
    let scoped_path = format!("/extensions/v1/sessions/{session}/runs/{run}/events");
    assert!(wait_until(Duration::from_secs(5), || {
        let (status, raw) = request_bytes(
            port,
            "GET",
            &scoped_path,
            &extension_headers(&token, INSTALLATION, None),
            None,
        );
        status == 409
            && String::from_utf8_lossy(&raw).contains("legacy event stream state is retained")
    }));
    let (status, body) = round_trip(
        port,
        &format!(
            "GET {legacy_path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {BEARER}\r\n\r\n"
        ),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("run-finished"),
        "legacy reconnect missed terminal: {text}"
    );
    assert!(text.contains("completed"), "{text}");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}
#[test]
fn scoped_snapshot_and_events_do_not_distinguish_foreign_from_unknown_runs() {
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
        Some("create-oracle"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{created}");
    let session = created["session"].as_str().expect("session");
    let legacy_runs = format!("/sessions/{session}/runs");
    let (status, operator) = bearer_request(
        port,
        "POST",
        &legacy_runs,
        Some(r#"{"input":"operator run","mode":"auto"}"#),
    );
    assert_eq!(status, 201, "{operator}");
    let foreign_run = operator["run"].as_str().expect("operator run");
    assert_eq!(
        wait_bearer_finalized(port, session, foreign_run)["outcome"],
        "completed"
    );

    let headers = extension_headers(&token, INSTALLATION, None);
    let foreign_snapshot = format!("/extensions/v1/sessions/{session}/snapshot?run={foreign_run}");
    let unknown_snapshot = format!("/extensions/v1/sessions/{session}/snapshot?run=missing-run");
    let foreign_snapshot = request_bytes(port, "GET", &foreign_snapshot, &headers, None);
    let unknown_snapshot = request_bytes(port, "GET", &unknown_snapshot, &headers, None);
    assert_eq!(
        foreign_snapshot.0,
        403,
        "{}",
        String::from_utf8_lossy(&foreign_snapshot.1)
    );
    assert_eq!(foreign_snapshot, unknown_snapshot);

    let foreign_events = format!("/extensions/v1/sessions/{session}/runs/{foreign_run}/events");
    let unknown_events = format!("/extensions/v1/sessions/{session}/runs/missing-run/events");
    let foreign_events = request_bytes(port, "GET", &foreign_events, &headers, None);
    let unknown_events = request_bytes(port, "GET", &unknown_events, &headers, None);
    assert_eq!(
        foreign_events.0,
        403,
        "{}",
        String::from_utf8_lossy(&foreign_events.1)
    );
    assert_eq!(foreign_events, unknown_events);
    assert_no_secret(&foreign_snapshot.1, &token, INSTALLATION);
    assert_no_secret(&foreign_events.1, &token, INSTALLATION);
}
#[test]
fn revocation_while_run_is_in_flight_records_one_admitted_request() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock): (String, Mock) = serve_mock_with_rejection(1_048_576, move |_| {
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
    let session = created["session"].as_str().expect("session").to_owned();
    let runs = format!("/extensions/v1/sessions/{session}/runs");
    let (status, submitted) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("submit-1"),
        Some(r#"{"input":"hold me"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

    // Admission happened before revocation: this accepted in-flight request is
    // recorded by its 201 response and one provider call. Revocation then cuts
    // off extension access while the normal operator surface can reconcile it.
    assert!(control.revoke(&token));
    let snapshot_ext = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    assert_eq!(
        extension_request(port, "GET", &snapshot_ext, &token, INSTALLATION, None, None,).0,
        401
    );
    release_tx.send(()).expect("release provider");
    let snapshot = wait_bearer_finalized(port, &session, &run);
    assert_eq!(snapshot["outcome"], "refused", "{snapshot}");
    assert_eq!(snapshot["run"], run);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        mock.hits.load(Ordering::SeqCst),
        1,
        "revocation caused no retry or second dispatch"
    );
}
#[test]
fn independent_scoped_projection_and_operator_sse_overlap_for_same_run() {
    independent_projection_with_operator_sse(ProjectionCase::Ordinary);
}
#[test]
fn independent_lifecycle_projection_is_sanitized_and_opt_in() {
    independent_projection_with_operator_sse(ProjectionCase::Lifecycle);
}
#[test]
fn independent_projection_revocation_cuts_subscriber_and_preserves_operator_sse() {
    independent_projection_with_operator_sse(ProjectionCase::Revoke);
}
