use super::*;

#[test]
fn scoped_unconsumed_steer_never_starts_a_follow_up_run() {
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
        [
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunSteer,
            Operation::RunSnapshot,
            Operation::RunObserve,
        ],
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
        Some("create-steer-only"),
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
        Some("submit-steer-only"),
        Some(r#"{"input":"first task"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("provider reached");
    let steer_body = format!(
        r#"{{"input":"unconsumed steer","delivery":"steer","submission_id":"steer-only","run":"{run}"}}"#
    );
    let (status, steering) = extension_request(
        port,
        "POST",
        &runs,
        &token,
        INSTALLATION,
        Some("steer-only-op"),
        Some(&steer_body),
    );
    assert_eq!(status, 202, "{steering}");
    release_tx.send(()).expect("release provider");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    // The inbox watcher settles unconsumed steering after terminal publication.
    let deadline = Instant::now() + Duration::from_secs(5);
    let path = format!("/sessions/{session}/inbox");
    loop {
        let (status, inbox) = bearer_request(port, "GET", &path, None);
        assert_eq!(status, 200, "{inbox}");
        assert!(inbox["active_run"].is_null(), "{inbox}");
        assert!(
            inbox["recent"].as_array().is_some_and(Vec::is_empty),
            "{inbox}"
        );
        let items = inbox["items"].as_array().expect("inbox items");
        if items.is_empty() {
            break;
        }
        assert_eq!(items.len(), 1, "{inbox}");
        assert_eq!(items[0]["id"], "steer-only", "{inbox}");
        assert!(Instant::now() < deadline, "steer did not expire: {inbox}");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}
