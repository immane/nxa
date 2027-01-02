use super::*;

#[cfg(unix)]
#[test]
fn scoped_explicit_restore_requires_binding_and_restores_owned_session() {
    use nxa_core::{STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore};

    let saved = "saved-session-one";
    let store_root = temp("restore-v6-store").join("sessions");
    let mut writer = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("v6 store opens")
    .for_project("project-1")
    .expect("project-1 scope");
    let id = SessionId::new(saved).unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                id.clone(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                "extension",
            )
            .unwrap(),
        )
        .expect("saved session");
    writer.close_session(&id);
    drop(writer);
    let store = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("v6 store reopens");
    let (base, mock) = serve_mock();
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    assert_scoped_explicit_restore(
        &control,
        &base,
        &mock,
        nxa_runtime::SessionStoreHandle::new(Box::new(store)),
        None,
        saved,
    );
}
#[cfg(unix)]
#[test]
fn restored_session_with_the_same_id_cannot_inherit_extension_ownership() {
    let store_dir = temp("store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_dir.join("sessions"))
        .expect("private store");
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
        5_000,
    );
    let (port, _, _) = spawn_with_store(
        Arc::clone(&control),
        &base,
        Some(nxa_runtime::SessionStoreHandle::new(Box::new(store))),
    );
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
        Some(r#"{"input":"persist this session"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let run = submitted["run"].as_str().expect("run");
    let snapshot = wait_extension_finalized(port, session, run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");
    assert!(wait_until(Duration::from_secs(5), || {
        mock.hits.load(Ordering::SeqCst) == 1
    }));

    // A trusted client may replace this idle saved session under the same
    // identity with different provider/model bindings. It must not inherit
    // the scoped extension's ownership through the reused session string.
    let restore_path = format!("/sessions/{session}/restore");
    let deadline = Instant::now() + Duration::from_secs(5);
    let restored = loop {
        let (status, restored) = bearer_request(
            port,
            "POST",
            &restore_path,
            Some(r#"{"provider":"mock","model":"other"}"#),
        );
        if status == 200 {
            break restored;
        }
        assert_eq!(status, 409, "{restored}");
        assert!(
            Instant::now() < deadline,
            "completed extension session never became reclaimable: {restored}"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(restored["session"], session);
    let snapshot_path = format!("/extensions/v1/sessions/{session}/snapshot?run={run}");
    assert_eq!(
        extension_request(
            port,
            "GET",
            &snapshot_path,
            &token,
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
            &token,
            INSTALLATION,
            Some("submit-rebound"),
            Some(r#"{"input":"must be refused"}"#),
        )
        .0,
        403
    );
    let (status, next_created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-2"),
        Some(r#"{"provider":"mock","model":"m"}"#),
    );
    assert_eq!(status, 201, "{next_created}");
    assert_ne!(next_created["session"], json!(session));
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
}
#[cfg(unix)]
#[test]
fn same_settings_legacy_restore_and_foreign_run_steer_drop_extension_access() {
    let (arrived_tx, arrived_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (base, mock) = serve_mock_with_rejection(1_048_576, move |_| {
        let _ = arrived_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        false
    });
    let store_dir = temp("same-settings-store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_dir.join("sessions"))
        .expect("private store");
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let token = issue_grant(
        &control,
        "planner",
        "project-1",
        1,
        all_operations(),
        1,
        3,
        50_000,
    );
    let (port, _, _) = spawn_with_store(
        Arc::clone(&control),
        &base,
        Some(nxa_runtime::SessionStoreHandle::new(Box::new(store))),
    );
    let (status, created) = extension_request(
        port,
        "POST",
        "/extensions/v1/sessions",
        &token,
        INSTALLATION,
        Some("create-same-settings"),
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
        Some("submit-same-settings"),
        Some(r#"{"input":"first extension run"}"#),
    );
    assert_eq!(status, 201, "{submitted}");
    let extension_run = submitted["run"].as_str().expect("run").to_owned();
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("first provider reached");
    release_tx.send(()).expect("release first provider");
    let snapshot = wait_extension_finalized(port, session, &extension_run, &token, INSTALLATION);
    assert_eq!(snapshot["outcome"], "completed");

    // The trusted operator can submit a writable run into the same session.
    // Session ownership must not let the extension steer that foreign run.
    let legacy_runs = format!("/sessions/{session}/runs");
    let (status, operator) = bearer_request(
        port,
        "POST",
        &legacy_runs,
        Some(r#"{"input":"operator run","mode":"auto"}"#),
    );
    assert_eq!(status, 201, "{operator}");
    let operator_run = operator["run"].as_str().expect("operator run");
    arrived_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("operator provider reached");
    let foreign_snapshot = format!("/extensions/v1/sessions/{session}/snapshot?run={operator_run}");
    let (status, refused) = extension_request(
        port,
        "GET",
        &foreign_snapshot,
        &token,
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 403, "{refused}");
    let (status, refused) = extension_request(
        port,
        "GET",
        &format!("/extensions/v1/sessions/{session}/runs/{operator_run}/events"),
        &token,
        INSTALLATION,
        None,
        None,
    );
    assert_eq!(status, 403, "{refused}");
    let (status, refused) = extension_request(
        port,
        "POST",
        &format!("/extensions/v1/sessions/{session}/runs/{operator_run}/cancel"),
        &token,
        INSTALLATION,
        Some("cancel-foreign"),
        Some("{}"),
    );
    assert_eq!(status, 403, "{refused}");
    let steer = format!(
        r#"{{"input":"injected steering","delivery":"steer","submission_id":"foreign-steer","run":"{operator_run}"}}"#
    );
    let (status, refused) = extension_request(
        port,
        "POST",
        &scoped_runs,
        &token,
        INSTALLATION,
        Some("steer-foreign"),
        Some(&steer),
    );
    assert_eq!(status, 403, "{refused}");
    release_tx.send(()).expect("release operator provider");
    let operator_snapshot = wait_bearer_finalized(port, session, operator_run);
    assert_eq!(operator_snapshot["outcome"], "completed");

    // Reclaiming the idle identical configuration must replace the live
    // instance without preserving the previous extension ownership stamp.
    let restore_path = format!("/sessions/{session}/restore");
    let deadline = Instant::now() + Duration::from_secs(5);
    let restored = loop {
        let (status, restored) = bearer_request(
            port,
            "POST",
            &restore_path,
            Some(r#"{"provider":"mock","model":"m","delegation":false}"#),
        );
        if status == 200 {
            break restored;
        }
        assert_eq!(status, 409, "{restored}");
        assert!(
            Instant::now() < deadline,
            "completed extension session never became reclaimable: {restored}"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(restored["session"], session);
    let snapshot_path = format!("/extensions/v1/sessions/{session}/snapshot?run={extension_run}");
    assert_eq!(
        extension_request(
            port,
            "GET",
            &snapshot_path,
            &token,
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
            &scoped_runs,
            &token,
            INSTALLATION,
            Some("submit-after-same-settings"),
            Some(r#"{"input":"must be refused"}"#),
        )
        .0,
        403
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
}
#[cfg(unix)]
#[test]
fn fork_before_refuses_stale_selection_and_branches_retained_history() {
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };

    let directory = temp("fork-before-store");
    let store_root = directory.join("sessions");
    let store = nxa_session::DirectorySessionStore::open_unix(
        &store_root,
        nxa_session::UnixStoreMode::Normal,
    )
    .expect("session store opens");
    let mut writer = store.for_project("default").expect("project store");
    let store = nxa_runtime::SessionStoreHandle::new(Box::new(store));
    let probe = store.clone();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("executor");
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server.set_session_store(store);
    let token = server.create_session().expect("live session");
    let session_id = SessionId::new(&token).expect("session id");
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                session_id.clone(),
                STORE_FORMAT_REVISION,
                7,
                Vec::new(),
                "extension",
            )
            .expect("checkpoint"),
        )
        .expect("session initializes");
    let run = RunId::new("run-fork-before").expect("run id");
    let history = [
        ModelContextItem::user_text("keep").expect("prompt"),
        ModelContextItem::assistant_text("answer", "kept").expect("answer"),
        ModelContextItem::user_text("edit").expect("prompt"),
        ModelContextItem::assistant_text("answer-later", "discarded").expect("answer"),
    ];
    assert_eq!(
        writer
            .append_source_items(&session_id, &run, &history)
            .expect("history stored"),
        4
    );
    writer.close_session(&session_id);
    drop(writer);
    let before = probe
        .load_source_records(&session_id, 0, 64)
        .expect("stored source history");
    assert_eq!(before.len(), 4);
    assert_eq!(probe.list_sessions(10).expect("listing").len(), 1);

    // The observed revision or head is stale after source advanced to 4.
    assert!(server.fork_before(&token, 3, 6, 4).is_err());
    assert!(server.fork_before(&token, 3, 7, 3).is_err());
    assert_eq!(
        probe
            .load_source_records(&session_id, 0, 64)
            .expect("source history"),
        before,
        "stale rewind must not change source history"
    );
    assert_eq!(probe.last_source_sequence(&session_id).expect("head"), 4);
    assert_eq!(probe.list_sessions(10).expect("listing").len(), 1);

    let (branch, draft) = server
        .fork_before(&token, 3, 7, 4)
        .unwrap_or_else(|error| panic!("branch refused: {}", error.message()));
    assert_ne!(branch, token);
    assert_eq!(draft.text, "edit");
    assert!(draft.images.is_empty());
    assert_eq!(
        probe
            .load_source_records(&session_id, 0, 64)
            .expect("source history"),
        before,
        "branching must not change source history"
    );
    assert_eq!(probe.last_source_sequence(&session_id).expect("head"), 4);
    let branch_id = SessionId::new(&branch).expect("branch id");
    assert!(
        probe
            .saved_identity(&branch_id)
            .expect("identity lookup")
            .is_some_and(|(project, _, _)| project == "default"),
        "branch is persisted in the source project"
    );
    let retained = probe
        .load_source_records(&branch_id, 0, 64)
        .expect("branch history");
    assert_eq!(retained.len(), 2);
    assert_eq!(retained[0].session(), &branch_id);
    assert_eq!(retained[0].sequence(), 1);
    assert_eq!(retained[0].item(), before[0].item());
    assert_eq!(retained[1].session(), &branch_id);
    assert_eq!(retained[1].sequence(), 2);
    assert_eq!(retained[1].item(), before[1].item());
    assert_eq!(probe.list_sessions(10).expect("listing").len(), 2);

    drop(probe);
    drop(server);
    drop(executor);
    let _ = std::fs::remove_dir_all(directory);
}
