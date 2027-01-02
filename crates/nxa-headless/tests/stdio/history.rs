use super::*;

#[test]
fn handshake_reports_ready_fields_and_history_capability() {
    let mut child = StdioChild::spawn("ready", &["--scripted-provider"], &[]);
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["protocol"], 1);
    assert_eq!(ready["v"], 1);
    assert!(
        ready["server"]
            .as_str()
            .expect("server identity")
            .starts_with("nxa-headless/")
    );
    let capabilities: HashSet<&str> = ready["capabilities"]
        .as_array()
        .expect("capabilities")
        .iter()
        .map(|value| value.as_str().expect("capability name"))
        .collect();
    for expected in [
        "sessions",
        "submit",
        "submit-model",
        "submit-read-only",
        "helpers-late-model-v1",
        "skills",
        "skills-catalog",
        "project-complete",
        "cancel",
        "approvals",
        "snapshot",
        "steer-v1",
        "execution-report-v1",
    ] {
        assert!(capabilities.contains(expected), "{capabilities:?}");
    }
    assert!(
        !capabilities.contains("history"),
        "history is only advertised with --history"
    );
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    assert!(
        capabilities.contains("task-views-v1"),
        "the internal task-view build advertises the capability: {capabilities:?}"
    );
    #[cfg(not(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    )))]
    assert!(
        !capabilities.contains("task-views-v1"),
        "default and unsupported builds omit the internal capability: {capabilities:?}"
    );
    assert_eq!(ready["limits"]["max_frame_bytes"], 1_048_576_u64);
    assert_eq!(ready["limits"]["max_pending_requests"], 64);
    assert_eq!(ready["limits"]["max_sessions"], 8);
    assert_eq!(
        ready["workspace"]["root"],
        Value::Null,
        "no --tools-root reports a null workspace"
    );
    assert_eq!(
        ready["workspace"]["execution"], "local",
        "ready reports the execution mode"
    );
    assert_eq!(
        ready["execution"],
        json!({"backend": "none", "permission_mode": null}),
        "tool-free ready reports the resolved execution"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn history_list_already_open_restore_and_second_process_lock() {
    let history = TempDir::new("history-store");
    let history_arg = history.path.to_str().expect("history path");
    let mut child = StdioChild::spawn(
        "history",
        &["--scripted-provider", "--history", history_arg],
        &[],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("history"))
    );
    let session = create_session(&mut child, "create-history");
    let _run = submit(&mut child, "submit-history", &session, "history-run");
    let mut approvals = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "approval-required" {
            approvals += 1;
            let reply = approve_notice(&mut child, &format!("approve-history-{approvals}"), &event);
            assert_eq!(reply, "accepted", "{event:?}");
        }
        if event["payload"]["type"] == "run-finished" {
            break;
        }
    }

    child.send_value(&request(
        "list-1",
        "history.list",
        json!({ "request": "req-list-1", "limit": 10 }),
    ));
    let listed = child.wait_for_reply("list-1", WAIT);
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata page");
    assert!(
        sessions
            .iter()
            .any(|metadata| metadata["session"] == session),
        "{sessions:?}"
    );

    child.send_value(&request(
        "restore-1",
        "history.restore",
        json!({ "target": session }),
    ));
    let restored = child.wait_for_reply("restore-1", WAIT);
    assert_target_reply(&restored, "rejected", "already-open");

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let mut other = StdioChild::spawn(
            "other-history",
            &["--scripted-provider", "--history", history_arg],
            &[],
        );
        other.handshake();
        let reply = send_reply(
            &mut other,
            "busy-restore",
            "history.restore",
            json!({"target":session}),
        );
        assert_eq!(reply["reply"], "rejected", "{reply:?}");
        let listed = send_reply(
            &mut other,
            "still-visible",
            "history.list",
            json!({"request":"visible","limit":10}),
        );
        assert_eq!(listed["result"]["sessions"][0]["session"], session);
        other.close_stdin();
        assert_eq!(other.wait_exit(WAIT).code(), Some(0));
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let second = Command::new(bin())
            .args(["--stdio", "--scripted-provider", "--history", history_arg])
            .env("HOME", &child._home.path)
            .env("XDG_CONFIG_HOME", child._home.path.join("config"))
            .env_remove("NXA_CONFIG")
            .output()
            .expect("second child runs");
        assert_eq!(second.status.code(), Some(1));
        let line = String::from_utf8(second.stdout)
            .expect("stdout utf-8")
            .lines()
            .next()
            .expect("startup protocol error")
            .to_owned();
        let frame: Value = serde_json::from_str(&line).expect("startup frame is JSON");
        assert_eq!(frame["kind"], "protocol-error");
        assert_eq!(frame["code"], "startup-failed");
    }

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn shared_tui_history_lists_and_restores_only_the_current_project() {
    use nxa_core::store::StoredMessage;
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };

    let fixture = TempDir::new("shared-history-fixture");
    let workspace = fixture.path.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace directory");
    let config_path = fixture.path.join("config.json");
    let projects_path = fixture.path.join("server-projects.json");
    let mut catalog = nxa_config::projects::ProjectCatalog::default();
    let project = catalog
        .add("Workspace", &workspace)
        .expect("project admitted");
    catalog.save(&projects_path).expect("catalog saved");
    // The child's own catalog has the same ID but points at another workspace.
    let mut local_catalog = nxa_config::projects::ProjectCatalog::default();
    let unrelated = local_catalog.add("Unrelated", &fixture.path).unwrap();
    assert_eq!(unrelated.id, project.id);
    local_catalog
        .save(&nxa_config::projects::path_near_config(&config_path))
        .unwrap();
    let shared_directory = fixture.path.join("shared-store");
    let writer = nxa_session::DirectorySessionStore::open_unified(&shared_directory).unwrap();
    for (id, text) in [
        ("sess-shared-project", "shared project history"),
        ("sess-shared-second", "second project history"),
        ("sess-other-project", "other project history"),
    ] {
        let session = SessionId::new(id).expect("session id");
        let mut writer = writer
            .for_project(if id.starts_with("sess-shared-") {
                &project.id
            } else {
                "project-999"
            })
            .unwrap();
        let checkpoint = SessionCheckpoint::new(
            session.clone(),
            STORE_FORMAT_REVISION,
            1,
            vec![StoredMessage {
                source: "user".to_owned(),
                text: text.to_owned(),
                complete: true,
            }],
            "stdio-test",
        )
        .expect("checkpoint");
        writer
            .save_checkpoint(&checkpoint)
            .expect("checkpoint saved");
        let run = RunId::new(format!("run-{id}")).expect("run id");
        writer
            .append_source_record(
                &nxa_core::SourceRecord::new(
                    session,
                    1,
                    run,
                    ModelContextItem::user_text(text).expect("text item"),
                )
                .expect("source record"),
            )
            .expect("source appended");
    }
    let local_history = TempDir::new("shared-local-history");
    std::fs::write(local_history.path.join("session-store.json"), b"{}")
        .expect("local legacy marker is written");
    let shared_arg = shared_directory.to_str().expect("shared path");
    let workspace_arg = workspace.to_str().expect("workspace path");
    let config_arg = config_path.to_str().expect("config path");
    let local_arg = local_history.path.to_str().expect("local history path");
    let mut child = StdioChild::spawn(
        "shared-history-child",
        &[
            "--scripted-provider",
            "--history",
            local_arg,
            "--tools-root",
            workspace_arg,
            "--config",
            config_arg,
        ],
        &[
            ("NXA_TUI_SESSION_SOURCE", "shared"),
            ("NXA_TUI_SHARED_STORE", shared_arg),
            ("NXA_TUI_SHARED_PROJECTS", projects_path.to_str().unwrap()),
            ("NXA_TUI_SHARED_DEFAULT_PROJECT", ""),
        ],
    );
    child.handshake();
    let status = send_reply(&mut child, "status-local", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(
        status["result"]["legacy_present"], true,
        "local legacy status is independent of the selected shared source"
    );
    let first = send_reply(
        &mut child,
        "page-one",
        "history.list",
        json!({"request":"req-page-one","limit":1}),
    );
    assert_eq!(
        first["result"]["sessions"][0]["session"],
        "sess-shared-project"
    );
    let cursor = first["result"]["cursor"].as_str().expect("continuation");
    let second = send_reply(
        &mut child,
        "page-two",
        "history.list",
        json!({"request":"req-page-two","limit":1,"cursor":cursor}),
    );
    assert_eq!(
        second["result"]["sessions"][0]["session"],
        "sess-shared-second"
    );
    assert!(second["result"]["cursor"].is_null());
    let listed = send_reply(
        &mut child,
        "list-shared",
        "history.list",
        json!({ "request": "req-list-shared", "limit": 10 }),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert!(
        sessions
            .iter()
            .any(|metadata| metadata["session"] == "sess-shared-project"),
        "{sessions:?}"
    );
    assert!(
        !sessions
            .iter()
            .any(|metadata| metadata["session"] == "sess-other-project"),
        "another project's session must stay hidden: {sessions:?}"
    );

    let hidden = send_reply(
        &mut child,
        "restore-hidden",
        "history.restore",
        json!({ "target": "sess-other-project" }),
    );
    assert_target_reply(&hidden, "stale", "unknown-target");

    let restored = send_reply(
        &mut child,
        "restore-shared",
        "history.restore",
        json!({ "target": "sess-shared-project" }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    let history = restored["result"]["restored"]["restored_history"]
        .as_array()
        .expect("restored history");
    assert!(
        history
            .iter()
            .any(|item| item["type"] == "user-text" && item["text"] == "shared project history"),
        "{history:?}"
    );
    assert_eq!(
        writer
            .list_sessions(10)
            .expect("writer still owns its lock")
            .len(),
        3
    );

    std::fs::write(&projects_path, "invalid").unwrap();
    let degraded = send_reply(
        &mut child,
        "list-degraded",
        "history.list",
        json!({ "request": "req-list-degraded", "limit": 10 }),
    );
    assert_eq!(degraded["reply"], "rejected");
    let unavailable = send_reply(
        &mut child,
        "restore-unavailable",
        "history.restore",
        json!({ "target": "sess-other-project" }),
    );
    assert_eq!(unavailable["reply"], "rejected", "{unavailable:?}");
    assert_eq!(unavailable["error"]["code"], "history-unavailable");

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    drop(writer);
    assert!(!local_history.path.join("session-index.json").exists());
    let saved = nxa_session::DirectorySessionStore::open_unified(&shared_directory).unwrap();
    assert_eq!(
        saved
            .last_source_sequence(&SessionId::new("sess-shared-project").unwrap())
            .unwrap(),
        1
    );
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn legacy_history_layout_is_refused_without_modifying_files() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = TempDir::new("history-legacy-layout");
    let store = fixture.path.join("store");
    std::fs::create_dir(&store).expect("store directory");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o700))
        .expect("private store directory");
    let legacy_files: [(&str, &[u8]); 3] = [
        (
            "session-store.json",
            br#"{"revision":5,"sessions":[],"sentinel":"legacy-store"}"#,
        ),
        (
            "session-store.operations.jsonl",
            br#"{"revision":1,"kind":"intent","record":{"sentinel":"legacy-operation"}}"#,
        ),
        ("session-pending.json", br#"{"sentinel":"legacy-pending"}"#),
    ];
    for &(name, bytes) in &legacy_files {
        std::fs::write(store.join(name), bytes).expect("legacy fixture writes");
    }
    let before = snapshot_tree(&fixture.path);
    let store_arg = store.to_str().expect("store path");
    let output = startup_output("history-legacy-layout", &["--history", store_arg], &[]);
    assert_startup_failure(&output, UNSUPPORTED_STORE_LAYOUT);
    assert_eq!(
        snapshot_tree(&fixture.path),
        before,
        "the legacy store tree must stay unchanged"
    );
    assert!(
        !sibling_migration_lock(&store).exists(),
        "refusing a legacy layout must not create a sibling migration lock"
    );
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn shared_history_without_a_source_reports_unknown_targets_without_storage_errors() {
    let history = TempDir::new("history-no-source");
    let mut child = StdioChild::spawn(
        "shared-history-no-source",
        &[
            "--scripted-provider",
            "--history",
            history.path.to_str().unwrap(),
            "--tools-root",
            history.path.to_str().unwrap(),
        ],
        &[
            ("NXA_TUI_SESSION_SOURCE", "shared"),
            ("NXA_TUI_SHARED_STORE", ""),
            (
                "NXA_TUI_SHARED_DEFAULT_PROJECT",
                history.path.to_str().unwrap(),
            ),
        ],
    );
    child.handshake();
    let listed = send_reply(
        &mut child,
        "list-empty",
        "history.list",
        json!({"request":"req-empty","limit":10}),
    );
    assert_eq!(listed["reply"], "accepted");
    assert_eq!(listed["result"]["sessions"], json!([]));
    assert!(listed["result"].get("shared_unavailable").is_none());
    let unknown = send_reply(
        &mut child,
        "restore-unknown",
        "history.restore",
        json!({"target":"sess-unknown"}),
    );
    assert_target_reply(&unknown, "stale", "unknown-target");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn history_restore_creates_the_saved_session_and_reports_workspace() {
    let history = TempDir::new("history-restore-live");
    let tools = TempDir::new("history-restore-tools");
    let history_arg = history.path.to_str().expect("history path");
    let tools_arg = tools.path.to_str().expect("tools path");
    let canonical_root = std::fs::canonicalize(&tools.path)
        .expect("canonical tools root")
        .to_str()
        .expect("tools root is text")
        .to_owned();

    let mut child = StdioChild::spawn(
        "history-restore-first",
        &[
            "--scripted-provider",
            "--history",
            history_arg,
            "--tools-root",
            tools_arg,
        ],
        &[],
    );
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert_eq!(ready["workspace"]["root"], canonical_root.as_str());
    let status = send_reply(&mut child, "status-first", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(status["result"]["legacy_present"], false);

    let session = create_session(&mut child, "create-restored");
    let first_run = submit(&mut child, "submit-restored", &session, "history-restore");
    let mut approvals = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "approval-required" {
            approvals += 1;
            let reply =
                approve_notice(&mut child, &format!("approve-restored-{approvals}"), &event);
            assert_eq!(reply, "accepted", "{event:?}");
        }
        if event["payload"]["type"] == "run-finished" {
            break;
        }
    }

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    std::fs::write(history.path.join("session-store.json"), b"{}")
        .expect("legacy marker is written");
    let mixed = snapshot_tree(&history.path);
    let refused = startup_output(
        "history-restore-mixed",
        &[
            "--scripted-provider",
            "--history",
            history_arg,
            "--tools-root",
            tools_arg,
        ],
        &[],
    );
    assert_startup_failure(&refused, UNSUPPORTED_STORE_LAYOUT);
    assert_eq!(
        snapshot_tree(&history.path),
        mixed,
        "mixed legacy and revision-6 history must stay unchanged"
    );
    assert!(
        !sibling_migration_lock(&history.path).exists(),
        "refusing a mixed layout must not create a sibling migration lock"
    );
    std::fs::remove_file(history.path.join("session-store.json"))
        .expect("legacy marker is removed");

    let mut child = StdioChild::spawn(
        "history-restore-second",
        &[
            "--scripted-provider",
            "--history",
            history_arg,
            "--tools-root",
            tools_arg,
        ],
        &[],
    );
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert_eq!(ready["workspace"]["root"], canonical_root.as_str());
    let status = send_reply(&mut child, "status-second", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(status["result"]["legacy_present"], false);

    // The TUI creates a fresh slot on startup before the user asks to
    // restore. That slot must not claim an ID from the previous child.
    let fresh_session = create_session(&mut child, "create-after-restart");
    assert_ne!(fresh_session, session);

    let listed = send_reply(
        &mut child,
        "list-restored",
        "history.list",
        json!({ "request": "req-list-restored", "limit": 10 }),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    assert!(
        listed["result"]["sessions"]
            .as_array()
            .expect("session metadata page")
            .iter()
            .any(|metadata| metadata["session"] == session),
        "{listed:?}"
    );

    let restored = send_reply(
        &mut child,
        "restore-live",
        "history.restore",
        json!({ "target": session }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    assert_eq!(restored["result"]["session"], session);
    let history_items = restored["result"]["restored"]["restored_history"]
        .as_array()
        .expect("bounded restored history");
    assert!(
        history_items
            .iter()
            .any(|item| { item["type"] == "user-text" && item["text"] == "history-restore" }),
        "the earlier transcript is restored: {history_items:?}"
    );

    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    {
        assert!(
            restored["result"].get("task_views").is_none(),
            "restore never reports negotiated task views: {restored:?}"
        );
        let denied = send_reply(
            &mut child,
            "restore-task-inspect",
            "task.inspect",
            json!({ "session": session, "action": "list" }),
        );
        assert_eq!(denied["reply"], "rejected", "{denied:?}");
        assert_eq!(
            denied["error"]["category"], "unsupported-capability",
            "{denied:?}"
        );
        assert_eq!(
            denied["error"]["code"], "task-views-unavailable",
            "{denied:?}"
        );
    }
    let twice = send_reply(
        &mut child,
        "restore-twice",
        "history.restore",
        json!({ "target": session }),
    );
    assert_target_reply(&twice, "rejected", "already-open");
    let unknown = send_reply(
        &mut child,
        "restore-unknown",
        "history.restore",
        json!({ "target": "sess-unknown" }),
    );
    assert_target_reply(&unknown, "stale", "unknown-target");

    let second_run = submit(
        &mut child,
        "submit-after-restore",
        &session,
        "after restore",
    );
    assert_ne!(second_run, first_run, "restore does not replay a run");

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    assert!(
        !sibling_migration_lock(&history.path).exists(),
        "revision-6 store opens must not create a sibling migration lock"
    );
}
#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn history_windows_list_restore_contention_and_delete() {
    let workspace = TempDir::new("win-history-workspace");
    let profile = Arc::new(TempDir::new("win-history-profile"));
    let workspace_arg = workspace.path.to_str().expect("workspace path");
    let args = [
        "--scripted-provider",
        "--history-default",
        "--strict-tools",
        "--tools-root",
        workspace_arg,
    ];
    let mut first = StdioChild::spawn_in(&profile, &args, &[]);
    first.handshake();
    let status = send_reply(&mut first, "status", "history.status", json!({}));
    assert_eq!(status["reply"], "accepted", "{status:?}");
    assert_eq!(status["result"]["legacy_present"], false);
    let imported = send_reply(&mut first, "import", "history.import", json!({}));
    assert_eq!(imported["reply"], "rejected", "{imported:?}");
    assert_eq!(
        imported["error"]["category"], "unsupported-capability",
        "{imported:?}"
    );
    assert_eq!(imported["error"]["code"], "migration-required");
    let first_session = create_session(&mut first, "create-first");
    let first_run = submit(&mut first, "submit-first", &first_session, "first prompt");
    finish_scripted_run(&mut first, "first");
    assert!(!first_run.is_empty());
    let restored_same = send_reply(
        &mut first,
        "restore-same",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_target_reply(&restored_same, "rejected", "already-open");
    let mut second = StdioChild::spawn_in(&profile, &args, &[]);
    second.handshake();
    let listed = send_reply(
        &mut second,
        "list-while-first",
        "history.list",
        json!({ "request": "req-list-while-first", "limit": 10 }),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    assert!(
        listed["result"]["sessions"]
            .as_array()
            .expect("session metadata")
            .iter()
            .any(|metadata| metadata["session"] == first_session),
        "{listed:?}"
    );
    let busy = send_reply(
        &mut second,
        "restore-busy",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_target_reply(&busy, "rejected", "session-busy");
    let second_session = create_session(&mut second, "create-second");
    let second_run = submit(
        &mut second,
        "submit-second",
        &second_session,
        "second prompt",
    );
    finish_scripted_run(&mut second, "second");
    let other_busy = send_reply(
        &mut first,
        "restore-other-busy",
        "history.restore",
        json!({ "target": second_session }),
    );
    assert_target_reply(&other_busy, "rejected", "session-busy");
    first.close_stdin();
    assert_eq!(first.wait_exit(WAIT).code(), Some(0));
    second.close_stdin();
    assert_eq!(second.wait_exit(WAIT).code(), Some(0));

    let mut third = StdioChild::spawn_in(&profile, &args, &[]);
    third.handshake();
    let listed = send_reply(
        &mut third,
        "list-both",
        "history.list",
        json!({ "request": "req-list-both", "limit": 10 }),
    );
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert_eq!(sessions.len(), 2, "{listed:?}");
    let restored = send_reply(
        &mut third,
        "restore-first",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    let restored_history = restored["result"]["restored"]["restored_history"]
        .as_array()
        .expect("restored history");
    assert!(
        restored_history
            .iter()
            .any(|item| item["type"] == "user-text" && item["text"] == "first prompt"),
        "{restored_history:?}"
    );
    let continued = submit(
        &mut third,
        "submit-continued",
        &first_session,
        "continued prompt",
    );
    assert_ne!(continued, first_run);
    finish_scripted_run(&mut third, "continued");
    let closed = send_reply(
        &mut third,
        "close-first",
        "session.close",
        json!({ "session": first_session }),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    let deleted = send_reply(
        &mut third,
        "delete-first",
        "history.delete",
        json!({ "target": first_session }),
    );
    assert_eq!(deleted["reply"], "accepted", "{deleted:?}");
    let listed = send_reply(
        &mut third,
        "list-after-delete",
        "history.list",
        json!({ "request": "req-list-after-delete", "limit": 10 }),
    );
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert_eq!(sessions.len(), 1, "{listed:?}");
    assert_eq!(sessions[0]["session"], second_session.as_str());
    third.close_stdin();
    assert_eq!(third.wait_exit(WAIT).code(), Some(0));

    let mut fourth = StdioChild::spawn_in(&profile, &args, &[]);
    fourth.handshake();
    let listed = send_reply(
        &mut fourth,
        "list-reopened",
        "history.list",
        json!({ "request": "req-list-reopened", "limit": 10 }),
    );
    let sessions = listed["result"]["sessions"]
        .as_array()
        .expect("session metadata");
    assert_eq!(sessions.len(), 1, "{listed:?}");
    assert_eq!(sessions[0]["session"], second_session.as_str());
    let stale = send_reply(
        &mut fourth,
        "restore-deleted",
        "history.restore",
        json!({ "target": first_session }),
    );
    assert_target_reply(&stale, "stale", "unknown-target");
    assert!(!second_run.is_empty());
    fourth.close_stdin();
    assert_eq!(fourth.wait_exit(WAIT).code(), Some(0));
}
#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn history_windows_legacy_layout_is_refused_without_changes() {
    let workspace = TempDir::new("win-history-legacy-workspace");
    let profile = Arc::new(TempDir::new("win-history-legacy-profile"));
    let workspace_arg = workspace.path.to_str().expect("workspace path");
    let args = [
        "--scripted-provider",
        "--history-default",
        "--strict-tools",
        "--tools-root",
        workspace_arg,
    ];
    let mut child = StdioChild::spawn_in(&profile, &args, &[]);
    child.handshake();
    let session = create_session(&mut child, "create-legacy");
    let _run = submit(&mut child, "submit-legacy", &session, "legacy baseline");
    finish_scripted_run(&mut child, "legacy");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    let sessions = profile.path.join(r"AppData\Local\nxa\sessions");
    let checkout: Vec<_> = std::fs::read_dir(&sessions)
        .expect("managed sessions root")
        .map(|entry| entry.expect("checkout entry").path())
        .collect();
    assert_eq!(checkout.len(), 1, "{checkout:?}");
    let checkout = &checkout[0];
    let owner = checkout.join("owner");
    std::fs::create_dir(&owner).expect("legacy owner directory");
    std::fs::write(owner.join("legacy.bin"), b"synthetic legacy sentinel")
        .expect("legacy sentinel");
    let before = snapshot_tree(checkout);

    let mut refused = StdioChild::spawn_in(&profile, &args, &[]);
    refused.send_value(&hello(1, 1));
    let error = refused.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "startup-failed");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("unsupported Windows")),
        "{error:?}"
    );
    assert_eq!(refused.wait_exit(WAIT).code(), Some(1));
    assert_eq!(snapshot_tree(checkout), before);
    assert_eq!(
        std::fs::read(owner.join("legacy.bin")).expect("legacy sentinel remains"),
        b"synthetic legacy sentinel"
    );

    let mut missing_root =
        StdioChild::spawn("win-history-missing-root", &["--history-default"], &[]);
    missing_root.send_value(&hello(1, 1));
    let error = missing_root.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "startup-failed");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("verified workspace")),
        "{error:?}"
    );
    assert_eq!(missing_root.wait_exit(WAIT).code(), Some(1));

    let output = startup_output(
        "win-history-explicit",
        &["--history", workspace_arg, "--scripted-provider"],
        &[],
    );
    assert_startup_failure(
        &output,
        "explicit session history paths are unavailable on Windows",
    );
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn history_import_list_and_delete_over_stdio() {
    use nxa_core::store::StoredMessage;
    use nxa_core::{STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore};

    let history = TempDir::new("history-import");
    let legacy_session = SessionId::new("session-legacy").expect("legacy session id");
    let mut store = nxa_session::DirectorySessionStore::open_unified(&history.path)
        .unwrap()
        .for_project("default")
        .unwrap();
    let checkpoint = SessionCheckpoint::new(
        legacy_session.clone(),
        STORE_FORMAT_REVISION,
        1,
        vec![StoredMessage {
            source: "user".to_owned(),
            text: "legacy input".to_owned(),
            complete: true,
        }],
        "legacy-profile",
    )
    .expect("legacy checkpoint");
    store
        .save_checkpoint(&checkpoint)
        .expect("legacy checkpoint saves");
    // Release the fixture's writer lease before the child takes ownership.
    drop(store);
    let history_arg = history.path.to_str().expect("history path");
    let mut child = StdioChild::spawn(
        "history-import-stdio",
        &["--scripted-provider", "--history", history_arg],
        &[],
    );
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("history"))
    );

    let imported = send_reply(&mut child, "import-1", "history.import", json!({}));
    assert_eq!(imported["reply"], "rejected", "{imported:?}");
    assert_eq!(
        imported["error"]["category"], "unsupported-capability",
        "{imported:?}"
    );
    assert_eq!(imported["error"]["code"], "migration-required");

    fn list(child: &mut StdioChild, id: &str) -> Vec<String> {
        let reply = send_reply(
            child,
            id,
            "history.list",
            json!({ "request": format!("req-{id}"), "limit": 10 }),
        );
        assert_eq!(reply["reply"], "accepted", "{reply:?}");
        reply["result"]["sessions"]
            .as_array()
            .expect("session metadata page")
            .iter()
            .map(|metadata| metadata["session"].as_str().expect("session id").to_owned())
            .collect()
    }
    let listed = list(&mut child, "list-1");
    assert!(
        listed.contains(&legacy_session.as_str().to_owned()),
        "{listed:?}"
    );

    let deleted = send_reply(
        &mut child,
        "delete-1",
        "history.delete",
        json!({ "target": legacy_session.as_str() }),
    );
    assert_eq!(deleted["reply"], "accepted", "{deleted:?}");
    let listed = list(&mut child, "list-2");
    assert!(
        !listed.contains(&legacy_session.as_str().to_owned()),
        "{listed:?}"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    // Without `--history` the capability is absent and every history
    // operation is refused as unsupported.
    let mut child = StdioChild::spawn("history-absent", &["--scripted-provider"], &[]);
    let ready = {
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT)
    };
    assert!(
        !ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("history"))
    );
    for (id, op, fields) in [
        (
            "absent-list",
            "history.list",
            json!({ "request": "req-absent-list", "limit": 10 }),
        ),
        ("absent-import", "history.import", json!({})),
        (
            "absent-delete",
            "history.delete",
            json!({ "target": "session-legacy" }),
        ),
        (
            "absent-restore",
            "history.restore",
            json!({ "target": "session-legacy" }),
        ),
    ] {
        let reply = send_reply(&mut child, id, op, fields);
        assert_eq!(reply["reply"], "rejected", "{reply:?}");
        assert_eq!(
            reply["error"]["category"], "unsupported-capability",
            "{reply:?}"
        );
        assert_eq!(reply["error"]["code"], "history-unavailable", "{reply:?}");
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn restored_workspace_session_accepts_an_explicit_live_model() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("restore-model-workspace");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let history = TempDir::new("restore-model-history");
    let profile = Arc::new(TempDir::new("restore-model-profile"));
    let config_dir = TempDir::new("restore-model-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let args = vec![
        "--config",
        config.to_str().expect("config path"),
        "--tools-root",
        workspace.path.to_str().expect("workspace path"),
        "--history",
        history.path.to_str().expect("history path"),
    ];
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let args = vec![
        "--config",
        config.to_str().expect("config path"),
        "--tools-root",
        workspace.path.to_str().expect("workspace path"),
        "--strict-tools",
        "--history-default",
    ];
    let env = [("NXA_STDIO_TEST_KEY", "test-key")];
    let mut child = StdioChild::spawn_in(&profile, &args, &env);
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-model", "model-a");
    let original = "remember this exact historical message";
    let first_run = submit(&mut child, "submit-original", &session, original);
    finish_run(&mut child, &first_run);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    let mut child = StdioChild::spawn_in(&profile, &args, &env);
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["protocol"], 1);
    let capacity = ready["limits"]["max_sessions"]
        .as_u64()
        .expect("max_sessions") as usize;
    for index in 0..=capacity {
        let failed = send_reply(
            &mut child,
            &format!("missing-{index}"),
            "history.restore",
            json!({ "target": format!("sess-missing-{index}") }),
        );
        assert_target_reply(&failed, "stale", "unknown-target");
    }
    let (fresh, created) =
        create_session_with_model(&mut child, "create-after-failed-restores", "model-a");
    assert_eq!(created["result"]["model"], "model-a", "{created:?}");
    assert_ne!(fresh, session);
    let restored = send_reply(
        &mut child,
        "restore",
        "history.restore",
        json!({
            "target": session,
            "helpers": true,
            "writable": true,
            "writable_helpers": true,
            "allow_helper_edits": true,
            "edit": true,
            "delivery": "steer"
        }),
    );
    assert_eq!(restored["reply"], "accepted", "{restored:?}");
    assert_eq!(
        mock.models(),
        ["a-model"],
        "restore never calls the provider"
    );
    assert!(
        child
            .next_frame_or_eof(Duration::from_millis(100))
            .is_none(),
        "restore starts no run and grants no default model"
    );

    let missing = submit_with_model(&mut child, "missing-model", &session, None);
    assert_target_reply(&missing, "rejected", "no-model");
    let follow_up = submit_with_model(&mut child, "follow-up", &session, Some("model-b"));
    assert_eq!(follow_up["reply"], "accepted", "{follow_up:?}");
    assert_eq!(follow_up["result"]["model"], "model-b");
    let run = follow_up["result"]["run"].as_str().expect("run");
    assert_ne!(run, first_run);
    finish_run(&mut child, run);
    assert_eq!(mock.models(), ["a-model", "b-model"]);
    let captured = mock.requests.lock().expect("requests lockable");
    let tools = captured[1]["tools"].as_array().expect("restored tools");
    assert!(
        tools.iter().all(|tool| {
            !tool["function"]["name"]
                .as_str()
                .unwrap_or_default()
                .starts_with("delegate_")
        }),
        "restore must not install Helper tools implicitly: {tools:?}"
    );
    let messages = captured[1]["messages"].as_array().expect("messages");
    assert!(
        messages
            .iter()
            .any(|message| { message["role"] == "user" && message["content"] == original }),
        "restored user text was missing from the follow-up: {messages:?}"
    );
    drop(captured);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn model_less_restore_limits_the_frame_but_keeps_history_for_large_window_submit() {
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };

    let mock = MockChat::spawn();
    let workspace = TempDir::new("large-restore-workspace");
    let history = TempDir::new("large-restore-history");
    let config_dir = TempDir::new("large-restore-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut document: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    document["models"][1]["context_window_tokens"] = json!(2_000_000);
    std::fs::write(&config, document.to_string()).unwrap();

    let session = SessionId::new("sess-large-restore").unwrap();
    let mut store = nxa_session::DirectorySessionStore::open_unified(&history.path)
        .unwrap()
        .for_project("default")
        .unwrap();
    let checkpoint = SessionCheckpoint::new(
        session.clone(),
        STORE_FORMAT_REVISION,
        0,
        Vec::new(),
        "stdio-test",
    )
    .unwrap();
    store.initialize_session(&checkpoint).unwrap();
    // Each exchange is 60 KB in memory but over 70 KB on the wire after
    // escaping. Only 14 of 20 fit, even though 17 would fit by raw text size.
    let mut items = Vec::new();
    for index in 0..20 {
        items.push(ModelContextItem::user_text(format!("exchange-{index}")).unwrap());
        items.push(
            ModelContextItem::assistant_text(format!("answer-{index}"), "abcde\"".repeat(10_000))
                .unwrap(),
        );
    }
    store
        .append_source_items(&session, &RunId::new("run-saved").unwrap(), &items)
        .unwrap();
    drop(store);

    let mut child = StdioChild::spawn(
        "large-restore",
        &[
            "--config",
            config.to_str().unwrap(),
            "--tools-root",
            workspace.path.to_str().unwrap(),
            "--history",
            history.path.to_str().unwrap(),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let restored = send_reply(
        &mut child,
        "restore",
        "history.restore",
        json!({ "target": session.as_str() }),
    );
    assert_eq!(restored["reply"], "accepted");
    assert!(child.last_raw_frame().len() <= nxa_wire::MAX_FRAME_BYTES);
    let display = nxa_wire::decode_command_response(&restored["result"]["restored"]).unwrap();
    assert_eq!(display.restored_omitted_items(), 12);
    assert_eq!(display.restored_history(), &items[12..]);
    assert!(mock.models().is_empty());

    let follow_up = submit_with_model(&mut child, "follow-up", session.as_str(), Some("model-b"));
    assert_eq!(follow_up["reply"], "accepted", "{follow_up:?}");
    finish_run(&mut child, follow_up["result"]["run"].as_str().unwrap());
    assert_eq!(mock.models(), ["b-model"]);
    let captured = mock.requests.lock().unwrap();
    let messages = captured[0]["messages"].as_array().unwrap();
    assert!(
        messages
            .iter()
            .any(|message| message["content"] == "exchange-0")
    );
    drop(captured);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn workspace_rules_reach_the_provider_without_history_or_helpers() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("rules-workspace");
    let project = TempDir::new("rules-project");
    std::fs::write(workspace.path.join("AGENTS.md"), "default-workspace-rule").unwrap();
    let config_dir = TempDir::new("rules-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "rules",
        &[
            "--config",
            config.to_str().unwrap(),
            "--tools-root",
            workspace.path.to_str().unwrap(),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    for (index, params) in [
        json!({"model": "model-a"}),
        json!({"model": "model-a", "project_root": project.path}),
    ]
    .into_iter()
    .enumerate()
    {
        let created = send_reply(
            &mut child,
            &format!("create-{index}"),
            "session.create",
            params,
        );
        let reply = submit_with_model(
            &mut child,
            &format!("run-{index}"),
            &session_of(&created),
            None,
        );
        finish_run(&mut child, reply["result"]["run"].as_str().unwrap());
    }
    let requests = mock.requests.lock().unwrap();
    assert!(
        requests[0]["messages"]
            .to_string()
            .contains("default-workspace-rule")
    );
    assert!(
        !requests[1]["messages"]
            .to_string()
            .contains("default-workspace-rule")
    );
    drop(requests);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn wire_project_root_cannot_retarget_a_history_workspace() {
    let workspace = TempDir::new("history-root-workspace");
    let other = TempDir::new("history-root-other");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let history = TempDir::new("history-root-store");
    let workspace_root = workspace
        .path
        .canonicalize()
        .expect("canonical workspace root");
    let other_root = other.path.canonicalize().expect("canonical other root");
    let workspace_arg = workspace_root.to_str().expect("workspace path");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let args = vec![
        "--scripted-provider",
        "--history",
        history.path.to_str().expect("history path"),
        "--tools-root",
        workspace_arg,
    ];
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let args = vec![
        "--scripted-provider",
        "--history-default",
        "--strict-tools",
        "--tools-root",
        workspace_arg,
    ];
    let mut child = StdioChild::spawn("history-root", &args, &[]);
    child.handshake();
    let rejected = send_reply(
        &mut child,
        "create-other",
        "session.create",
        json!({"project_root": other_root.to_str().expect("other path")}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "invalid-input",
        "{rejected:?}"
    );
    assert_eq!(
        rejected["error"]["code"], "session-create-failed",
        "{rejected:?}"
    );
    assert!(rejected.get("result").is_none(), "{rejected:?}");

    let listed = send_reply(
        &mut child,
        "list-after-reject",
        "history.list",
        json!({"request": "req-after-reject", "limit": 10}),
    );
    assert_eq!(listed["reply"], "accepted", "{listed:?}");
    assert_eq!(listed["result"]["sessions"], json!([]));

    let created = send_reply(
        &mut child,
        "create-same",
        "session.create",
        json!({"project_root": workspace_root.to_str().expect("workspace path")}),
    );
    assert_eq!(created["reply"], "accepted", "{created:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
