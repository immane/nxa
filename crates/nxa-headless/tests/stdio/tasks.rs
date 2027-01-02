use super::*;

#[cfg(not(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
)))]
#[test]
fn task_views_capability_and_requests_stay_unavailable_by_default() {
    let workspace = TempDir::new("task-views-off-workspace");
    let workspace_arg = workspace.path.to_str().expect("workspace path");
    let mut child = StdioChild::spawn(
        "task-views-off",
        &["--scripted-provider", "--tools-root", workspace_arg],
        &[],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    let capabilities = ready["capabilities"].as_array().expect("capabilities");
    assert!(
        !capabilities.contains(&json!("task-views-v1")),
        "default and unsupported builds never advertise task views: {capabilities:?}"
    );
    let rejected = send_reply(
        &mut child,
        "create-tasks-off",
        "session.create-tasks",
        json!({"model": "model-1"}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    assert!(rejected.get("result").is_none(), "{rejected:?}");

    child.send_value(&request("create-ordinary", "session.create", json!({})));
    let ordinary = child.wait_for_reply("create-ordinary", WAIT);
    assert_eq!(ordinary["reply"], "accepted", "{ordinary:?}");
    assert!(
        ordinary["result"].get("task_views").is_none(),
        "ordinary create keeps its old result shape: {ordinary:?}"
    );
    let session = session_of(&ordinary);
    let denied = send_reply(
        &mut child,
        "inspect-off",
        "task.inspect",
        json!({"session": session, "action": "list"}),
    );
    assert_eq!(denied["reply"], "rejected", "{denied:?}");
    assert_eq!(
        denied["error"]["category"], "unsupported-capability",
        "{denied:?}"
    );
    assert_eq!(denied["error"]["code"], "task-views-unavailable");
    let closed = send_reply(
        &mut child,
        "close-off",
        "session.close",
        json!({"session": session}),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_session_create_rejects_scripted_strict_and_workspace_less_modes() {
    let workspace = TempDir::new("task-reject-workspace");
    let workspace_arg = workspace.path.to_str().expect("workspace path");

    let mut scripted = StdioChild::spawn(
        "task-reject-scripted",
        &["--scripted-provider", "--tools-root", workspace_arg],
        &[],
    );
    scripted.send_value(&hello(1, 1));
    let ready = scripted.wait_for_kind("ready", WAIT);
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("task-views-v1"))
    );
    let rejected = send_reply(
        &mut scripted,
        "create-scripted-tasks",
        "session.create-tasks",
        json!({"model": "model-1", "helpers": true}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    assert!(rejected.get("result").is_none(), "{rejected:?}");
    let ordinary = create_session(&mut scripted, "create-scripted-ordinary");
    let denied = send_reply(
        &mut scripted,
        "inspect-scripted-ordinary",
        "task.inspect",
        json!({"session": ordinary, "action": "list"}),
    );
    assert_eq!(denied["reply"], "rejected", "{denied:?}");
    assert_eq!(
        denied["error"]["code"], "task-views-unavailable",
        "{denied:?}"
    );
    scripted.close_stdin();
    assert_eq!(scripted.wait_exit(WAIT).code(), Some(0));

    let mut strict = StdioChild::spawn(
        "task-reject-strict",
        &["--strict-tools", "--tools-root", workspace_arg],
        &[],
    );
    strict.handshake();
    let rejected = send_reply(
        &mut strict,
        "create-strict-tasks",
        "session.create-tasks",
        json!({}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    strict.close_stdin();
    assert_eq!(strict.wait_exit(WAIT).code(), Some(0));

    let mut unrestricted = StdioChild::spawn(
        "task-reject-unrestricted",
        &[
            "--tools-root",
            workspace_arg,
            "--permission-mode",
            "unrestricted",
        ],
        &[],
    );
    unrestricted.handshake();
    let rejected = send_reply(
        &mut unrestricted,
        "create-unrestricted-tasks",
        "session.create-tasks",
        json!({}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    unrestricted.close_stdin();
    assert_eq!(unrestricted.wait_exit(WAIT).code(), Some(0));

    let mut bare = StdioChild::spawn("task-reject-no-root", &[], &[]);
    bare.handshake();
    let rejected = send_reply(
        &mut bare,
        "create-bare-tasks",
        "session.create-tasks",
        json!({}),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["category"], "unsupported-capability",
        "{rejected:?}"
    );
    assert_eq!(rejected["error"]["code"], "task-views-unavailable");
    bare.close_stdin();
    assert_eq!(bare.wait_exit(WAIT).code(), Some(0));
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_views_list_output_stop_and_boundaries() {
    let workspace = TempDir::new("session-tasks-views-workspace");
    let pid_path = workspace.path.join("task.pid");
    let script = background_task_script(pid_path.to_string_lossy().into_owned());
    let fixture = spawn_task_child("session-tasks-views", &workspace, &[], script);
    let TaskChild {
        child,
        _mock,
        _config,
    } = fixture;
    let mut child = child;
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert!(
        ready["capabilities"]
            .as_array()
            .expect("capabilities")
            .contains(&json!("task-views-v1"))
    );

    let session = create_task_session(&mut child, "create-tasks", "model-a");
    let task_id = start_background_task(&mut child, "start-task", &session);
    let process = wait_background_process(&pid_path, WAIT);
    assert!(process.alive(), "background command is still running");

    let list = send_reply(
        &mut child,
        "list-1",
        "task.inspect",
        json!({"session": session, "action": "list"}),
    );
    assert_eq!(list["reply"], "accepted", "{list:?}");
    let jobs = list["result"].as_array().expect("direct list array");
    assert_eq!(jobs.len(), 1, "{list:?}");
    assert_eq!(jobs[0]["task_id"], task_id.as_str());
    assert_eq!(jobs[0]["status"], "running", "{list:?}");
    assert!(
        jobs[0]["run"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "{list:?}"
    );
    assert!(
        jobs[0]["call"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "{list:?}"
    );
    let run_id = jobs[0]["run"].as_str().expect("run id").to_owned();

    let mut page = Value::Null;
    for _ in 0..100 {
        let reply = send_reply(
            &mut child,
            "output-1",
            "task.inspect",
            json!({
                "session": session,
                "action": "output",
                "task_id": task_id,
                "stream": "stdout",
                "offset": 0,
            }),
        );
        assert_eq!(reply["reply"], "accepted", "{reply:?}");
        page = reply["result"].clone();
        if page["text"]
            .as_str()
            .is_some_and(|text| text.contains("hello"))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(page.is_object(), "output result is a direct page: {page:?}");
    assert!(
        page["text"]
            .as_str()
            .is_some_and(|text| text.contains("hello")),
        "{page:?}"
    );
    for field in ["offset", "next", "end", "discarded"] {
        assert!(page[field].is_u64(), "{field}: {page:?}");
    }
    assert_eq!(page["truncated"], false, "{page:?}");
    let repeated = send_reply(
        &mut child,
        "output-repeat",
        "task.inspect",
        json!({
            "session": session,
            "action": "output",
            "task_id": task_id,
            "stream": "stdout",
            "offset": 0,
        }),
    );
    assert_eq!(repeated["result"], page, "output pages are repeatable");

    let stderr_page = send_reply(
        &mut child,
        "output-stderr",
        "task.inspect",
        json!({
            "session": session,
            "action": "output",
            "task_id": task_id,
            "stream": "stderr",
            "offset": 0,
        }),
    );
    assert_eq!(stderr_page["reply"], "accepted", "{stderr_page:?}");
    assert_eq!(stderr_page["result"]["text"], "", "{stderr_page:?}");

    for (label, fields, expected, code) in [
        (
            "invalid-action",
            json!({"session": session, "action": "wait", "task_id": task_id}),
            "rejected",
            "invalid-task-request",
        ),
        (
            "list-extra",
            json!({"session": session, "action": "list", "offset": 1}),
            "rejected",
            "invalid-task-request",
        ),
        (
            "output-bad-stream",
            json!({
                "session": session,
                "action": "output",
                "task_id": task_id,
                "stream": "bogus",
            }),
            "rejected",
            "invalid-task-request",
        ),
        (
            "stop-offset",
            json!({
                "session": session,
                "action": "stop",
                "task_id": task_id,
                "offset": 1,
            }),
            "rejected",
            "invalid-task-request",
        ),
        (
            "output-missing-task",
            json!({
                "session": session,
                "action": "output",
                "task_id": "t-missing",
            }),
            "stale",
            "unknown-target",
        ),
        (
            "unknown-session",
            json!({"session": "sess-unknown", "action": "list"}),
            "stale",
            "unknown-target",
        ),
    ] {
        let reply = send_reply(&mut child, label, "task.inspect", fields);
        assert_eq!(reply["reply"], expected, "{label}: {reply:?}");
        assert_eq!(reply["error"]["code"], code, "{label}: {reply:?}");
        assert!(reply.get("result").is_none(), "{label}: {reply:?}");
    }

    let other = create_task_session(&mut child, "create-other", "model-a");
    let empty = send_reply(
        &mut child,
        "other-list",
        "task.inspect",
        json!({"session": other, "action": "list"}),
    );
    assert_eq!(empty["reply"], "accepted", "{empty:?}");
    assert_eq!(empty["result"], json!([]));
    let foreign = send_reply(
        &mut child,
        "foreign-output",
        "task.inspect",
        json!({
            "session": other,
            "action": "output",
            "task_id": task_id,
        }),
    );
    assert_eq!(foreign["reply"], "stale", "{foreign:?}");
    assert_eq!(foreign["error"]["code"], "unknown-target", "{foreign:?}");
    let closed_other = send_reply(
        &mut child,
        "close-other",
        "session.close",
        json!({"session": other}),
    );
    assert_eq!(closed_other["reply"], "accepted", "{closed_other:?}");

    child.send_value(&request(
        "create-ordinary",
        "session.create",
        json!({"model": "model-a"}),
    ));
    let ordinary = child.wait_for_reply("create-ordinary", WAIT);
    assert_eq!(ordinary["reply"], "accepted", "{ordinary:?}");
    assert!(
        ordinary["result"].get("task_views").is_none(),
        "ordinary session create keeps its existing result: {ordinary:?}"
    );
    let ordinary_session = session_of(&ordinary);
    let denied = send_reply(
        &mut child,
        "ordinary-inspect",
        "task.inspect",
        json!({"session": ordinary_session, "action": "list"}),
    );
    assert_eq!(denied["reply"], "rejected", "{denied:?}");
    assert_eq!(
        denied["error"]["category"], "unsupported-capability",
        "{denied:?}"
    );
    assert_eq!(denied["error"]["code"], "task-views-unavailable");
    let closed_ordinary = send_reply(
        &mut child,
        "close-ordinary",
        "session.close",
        json!({"session": ordinary_session}),
    );
    assert_eq!(closed_ordinary["reply"], "accepted", "{closed_ordinary:?}");

    let stopped = send_reply(
        &mut child,
        "stop-task",
        "task.inspect",
        json!({
            "session": session,
            "action": "stop",
            "task_id": task_id,
        }),
    );
    assert_eq!(stopped["reply"], "accepted", "{stopped:?}");
    assert_eq!(stopped["result"]["task_id"], task_id.as_str());
    assert!(stopped["result"]["status"].is_string(), "{stopped:?}");
    let mut terminal = None;
    for attempt in 0..200 {
        let listed = send_reply(
            &mut child,
            &format!("list-after-stop-{attempt}"),
            "task.inspect",
            json!({"session": session, "action": "list"}),
        );
        assert_eq!(listed["reply"], "accepted", "{listed:?}");
        let jobs = listed["result"].as_array().expect("list array");
        let job = jobs
            .iter()
            .find(|job| job["task_id"] == task_id.as_str())
            .expect("stopped task remains inspectable");
        let status = job["status"].as_str().expect("task status");
        if !matches!(status, "running" | "stopping" | "cleanup_pending") {
            terminal = Some(status.to_owned());
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        terminal.as_deref(),
        Some("cancelled"),
        "stop reaches one terminal snapshot"
    );
    assert!(
        !process.alive(),
        "stop waits for and reaps the owned process group"
    );
    assert_eq!(
        list["result"][0]["run"],
        run_id.as_str(),
        "the task stays bound to its originating run"
    );

    let closed = send_reply(
        &mut child,
        "close-tasks",
        "session.close",
        json!({"session": session}),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_session_close_and_eof_wait_for_owned_process_groups() {
    for (label, close_session) in [("session-tasks-close", true), ("session-tasks-eof", false)] {
        let workspace = TempDir::new(label);
        let pid_path = workspace.path.join("task.pid");
        let script = background_task_script(pid_path.to_string_lossy().into_owned());
        let fixture = spawn_task_child(label, &workspace, &[], script);
        let TaskChild {
            child,
            _mock,
            _config,
        } = fixture;
        let mut child = child;
        child.send_value(&hello(1, 1));
        child.wait_for_kind("ready", WAIT);
        let session = create_task_session(&mut child, "create-task", "model-a");
        let _task_id = start_background_task(&mut child, "start-task", &session);
        let process = wait_background_process(&pid_path, WAIT);
        assert!(process.alive(), "background command started");
        if close_session {
            let reply = send_reply(
                &mut child,
                "close-task",
                "session.close",
                json!({"session": session}),
            );
            assert_eq!(reply["reply"], "accepted", "{reply:?}");
            assert!(
                !process.alive(),
                "session.close must stop and reap the process group before replying"
            );
            child.close_stdin();
            assert_eq!(child.wait_exit(WAIT).code(), Some(0));
        } else {
            child.close_stdin();
            assert_eq!(child.wait_exit(WAIT).code(), Some(0));
            assert!(
                !process.alive(),
                "stdio EOF must stop and reap the process group before exiting"
            );
        }
    }
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn workspace_removal_revokes_task_views_and_reaps_owned_processes() {
    let workspace = TempDir::new("session-tasks-workspace-gone");
    let pid_path = workspace.path.join("task.pid");
    let script = background_task_script(pid_path.to_string_lossy().into_owned());
    let fixture = spawn_task_child("session-tasks-workspace-gone", &workspace, &[], script);
    let TaskChild {
        child,
        _mock,
        _config,
    } = fixture;
    let mut child = child;
    child.send_value(&hello(1, 1));
    child.wait_for_kind("ready", WAIT);
    let session = create_task_session(&mut child, "create-task", "model-a");
    let task_id = start_background_task(&mut child, "start-task", &session);
    let process = wait_background_process(&pid_path, WAIT);
    assert!(process.alive(), "background command started");

    std::fs::remove_dir_all(&workspace.path).expect("workspace root removal");
    let denied = send_reply(
        &mut child,
        "inspect-after-removal",
        "task.inspect",
        json!({"session": session, "action": "list"}),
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
    let denied_stop = send_reply(
        &mut child,
        "stop-after-removal",
        "task.inspect",
        json!({"session": session, "action": "stop", "task_id": task_id}),
    );
    assert_eq!(denied_stop["reply"], "rejected", "{denied_stop:?}");
    assert_eq!(
        denied_stop["error"]["code"], "task-views-unavailable",
        "{denied_stop:?}"
    );
    let deadline = Instant::now() + WAIT;
    while process.alive() {
        assert!(
            Instant::now() < deadline,
            "workspace revocation must cancel and reap the owned process group"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let closed = send_reply(
        &mut child,
        "close-after-removal",
        "session.close",
        json!({"session": session}),
    );
    assert_eq!(closed["reply"], "accepted", "{closed:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
