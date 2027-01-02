use super::*;

#[test]
fn flood_events_arrive_in_sequence_order_with_terminal_last() {
    let mut child = StdioChild::spawn("flood-order", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-flood-order");
    let run = submit(&mut child, "submit-flood-order", &session, "flood");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = None;
    loop {
        let frame = child
            .next_frame_or_eof(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|| panic!("stdout ended before the terminal\n{}", child.stderr()));
        if frame.get("kind").and_then(Value::as_str) != Some("event") {
            continue;
        }
        if frame.get("run").and_then(Value::as_str) != Some(run.as_str()) {
            continue;
        }
        let seq = frame["seq"].as_u64().expect("event sequence");
        if let Some(previous) = last {
            assert!(
                seq > previous,
                "flood event order is not increasing: seq {seq} after {previous}"
            );
        }
        last = Some(seq);
        if frame["payload"]["type"] == "run-finished" {
            assert_eq!(frame["payload"]["outcome"], "completed", "{frame:?}");
            break;
        }
    }
    let terminal = last.expect("at least one event");
    assert!(
        terminal > 0,
        "the flood run has data events before the terminal"
    );
    while let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        if frame.get("kind").and_then(Value::as_str) == Some("event")
            && frame.get("run").and_then(Value::as_str) == Some(run.as_str())
        {
            panic!("event after terminal: {frame:?}");
        }
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn steer_stages_for_owned_active_run_and_delivers_user_steered() {
    let mut child = StdioChild::spawn("steer", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-steer");
    let other = create_session(&mut child, "create-steer-other");
    let run = submit(&mut child, "submit-steer", &session, "hello");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    assert_eq!(notice["session"], session);

    let stale_cases = [
        (
            "steer-foreign-session",
            json!({
                "session": &other,
                "run": &run,
                "request": "req-steer-foreign-session",
                "text": "wrong session",
            }),
        ),
        (
            "steer-unknown-run",
            json!({
                "session": &session,
                "run": "run-never-started",
                "request": "req-steer-unknown-run",
                "text": "wrong run",
            }),
        ),
    ];
    for (id, fields) in stale_cases {
        let reply = send_reply(&mut child, id, "steer", fields);
        assert_target_reply(&reply, "stale", "unknown-target");
        assert!(reply.get("result").is_none(), "{reply:?}");
    }

    for (id, text) in [
        ("steer-empty", String::new()),
        (
            "steer-oversize",
            "x".repeat(nxa_core::commands::MAX_INPUT_BYTES + 1),
        ),
    ] {
        let reply = send_reply(
            &mut child,
            id,
            "steer",
            json!({
                "session": &session,
                "run": &run,
                "request": format!("req-{id}"),
                "text": text,
            }),
        );
        assert_eq!(reply["reply"], "rejected", "{id}: {reply:?}");
        assert_eq!(
            reply["error"]["category"], "invalid-input",
            "{id}: {reply:?}"
        );
        assert_eq!(
            reply["error"]["code"], "invalid-steer-request",
            "{id}: {reply:?}"
        );
        assert!(reply.get("result").is_none(), "{id}: {reply:?}");
    }

    let accepted = send_reply(
        &mut child,
        "steer-active",
        "steer",
        json!({
            "session": &session,
            "run": &run,
            "request": "req-steer-active",
            "text": "adjust course",
        }),
    );
    assert_eq!(accepted["reply"], "accepted", "{accepted:?}");
    assert!(
        accepted.get("result").is_none(),
        "accepted only stages steering: {accepted:?}"
    );

    // Still waiting for approval: staging must not publish UserSteered early.
    while let Some(frame) = child.next_frame_or_eof(Duration::from_millis(100)) {
        let kind = frame["payload"]["type"].as_str().unwrap_or_default();
        assert_ne!(kind, "user-steered", "{frame:?}");
        assert_ne!(kind, "run-finished", "{frame:?}");
    }

    assert_eq!(
        approve_notice(&mut child, "approve-steer", &notice),
        "accepted"
    );
    let mut delivered = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
                && frame.get("run").and_then(Value::as_str) == Some(run.as_str())
        });
        assert_eq!(event["session"], session);
        match event["payload"]["type"].as_str() {
            Some("user-steered") => {
                delivered += 1;
                assert_eq!(event["payload"]["id"], "req-steer-active");
                assert_eq!(event["payload"]["text"], "adjust course");
            }
            Some("run-finished") => {
                assert_eq!(event["payload"]["outcome"], "completed", "{event:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(
        delivered, 1,
        "steering is delivered once at a safe boundary"
    );

    let finished = send_reply(
        &mut child,
        "steer-finished",
        "steer",
        json!({
            "session": &session,
            "run": &run,
            "request": "req-steer-finished",
            "text": "too late",
        }),
    );
    assert_target_reply(&finished, "stale", "unknown-target");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn cancel_stops_an_active_run() {
    let mut child = StdioChild::spawn("cancel", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-cancel");
    let run = submit(&mut child, "submit-cancel", &session, "cancel-tool");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    child.send_value(&request(
        "cancel-1",
        "cancel",
        json!({
            "request": "req-cancel-1",
            "run": run,
        }),
    ));
    assert_eq!(child.wait_for_reply("cancel-1", WAIT)["reply"], "accepted");
    let finished = child.wait_for_event("run-finished", WAIT);
    assert_eq!(finished["payload"]["outcome"], "cancelled");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn helpers_run_read_only_over_stdio_with_explicit_collection() {
    let mock = MockChat::spawn_scripted(helper_script);
    let workspace = TempDir::new("helpers-workspace");
    std::fs::write(workspace.path.join("notes.txt"), "project evidence")
        .expect("workspace file writes");
    let config_dir = TempDir::new("helpers-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let base = write_exploration_base(&config_dir, &["model-b"]);
    let mut child = StdioChild::spawn(
        "helpers",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--base-config",
            base.to_str().expect("base config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    child.send_value(&request(
        "create-helpers",
        "session.create",
        json!({
            "model": "model-a",
            "helpers": true,
            "writable": true,
            "writable_helpers": true,
            "allow_helper_edits": true,
            "edit": true,
            "delivery": "steer"
        }),
    ));
    let created = child.wait_for_reply("create-helpers", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], true, "{created:?}");
    assert_eq!(created["result"]["writable"], true, "{created:?}");

    let reply = submit_with_model(&mut child, "submit-helpers", &session, None);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let run = reply["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    let requests = mock.requests.lock().expect("requests lockable").clone();
    assert!(
        requests.iter().any(|request| request["model"] == "b-model"),
        "the Helper reached the provider with the allowed exploration model"
    );
    let parent = requests
        .iter()
        .rfind(|request| request["model"] == "a-model")
        .expect("parent provider request");
    let delegate_start = parent["tools"]
        .as_array()
        .expect("tool definitions")
        .iter()
        .find(|tool| tool["function"]["name"] == "delegate_start")
        .expect("delegate_start tool");
    let properties = delegate_start["function"]["parameters"]["properties"]
        .as_object()
        .expect("delegate_start properties");
    assert!(
        !properties.contains_key("files") && !properties.contains_key("delivery"),
        "helper registration must not expose Edit or automatic delivery: {properties:?}"
    );
    let parent_messages = parent["messages"].as_array().expect("parent messages");
    let collected = parent_messages
        .iter()
        .rfind(|message| message["role"] == "tool")
        .and_then(|message| message["content"].as_str())
        .expect("parent collected tool result");
    assert!(
        collected.contains("helper read-only evidence"),
        "parent receives the collected Helper result: {collected}"
    );
    let helper_request = requests
        .iter()
        .find(|request| {
            request["model"] == "b-model"
                && request["messages"].as_array().is_some_and(|messages| {
                    messages.iter().any(|message| message["role"] == "tool")
                })
        })
        .expect("Helper request after its mutation attempt");
    let helper_result = helper_request["messages"]
        .as_array()
        .expect("helper messages")
        .iter()
        .rfind(|message| message["role"] == "tool")
        .and_then(|message| message["content"].as_str())
        .expect("helper tool result");
    assert!(
        helper_result.contains("unknown tool"),
        "a Helper cannot run a mutation tool: {helper_result}"
    );
    assert!(
        !workspace.path.join("mutated.txt").exists(),
        "the mutation tool had no effect"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn late_child_result_never_wakes_a_subsequent_turn() {
    fn wait_gate(gate: &(Mutex<bool>, std::sync::Condvar)) {
        let (lock, ready) = gate;
        let mut open = lock.lock().expect("gate lockable");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !*open && Instant::now() < deadline {
            let (guard, _) = ready
                .wait_timeout(open, deadline.saturating_duration_since(Instant::now()))
                .expect("gate wait");
            open = guard;
        }
        assert!(*open, "provider barrier timed out");
    }

    fn open_gate(gate: &(Mutex<bool>, std::sync::Condvar)) {
        let (lock, ready) = gate;
        *lock.lock().expect("gate lockable") = true;
        ready.notify_all();
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("provider binds");
    listener
        .set_nonblocking(true)
        .expect("provider is nonblocking");
    let endpoint = format!(
        "http://{}/v1",
        listener.local_addr().expect("provider address")
    );
    let requests = Arc::new(Mutex::new(Vec::new()));
    let child_gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let second_gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (child_started_tx, child_started_rx) = mpsc::channel();
    let (child_done_tx, child_done_rx) = mpsc::channel();
    let (second_started_tx, second_started_rx) = mpsc::channel();
    let worker_child = Arc::clone(&child_gate);
    let worker_second = Arc::clone(&second_gate);
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let recorded = Arc::clone(&requests);
    let worker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !worker_stop.load(Ordering::SeqCst) && Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_nonblocking(false)
                        .expect("provider stream blocks");
                    let recorded = Arc::clone(&recorded);
                    let child_gate = Arc::clone(&worker_child);
                    let second_gate = Arc::clone(&worker_second);
                    let child_started = child_started_tx.clone();
                    let child_done = child_done_tx.clone();
                    let second_started = second_started_tx.clone();
                    thread::spawn(move || {
                        let request = read_chat_request(&mut stream);
                        let model = request["model"].as_str().unwrap_or_default().to_owned();
                        let messages = request["messages"].as_array().cloned().unwrap_or_default();
                        let last_user = messages
                            .iter()
                            .rev()
                            .find(|message| message["role"] == "user")
                            .and_then(|message| message["content"].as_str())
                            .unwrap_or_default()
                            .to_owned();
                        recorded.lock().expect("requests lockable").push(request);
                        let body = if model == "b-model" {
                            let _ = child_started.send(());
                            wait_gate(&child_gate);
                            let body = text_sse("late child evidence");
                            write_chat_response(&mut stream, &body);
                            let _ = child_done.send(());
                            return;
                        } else if last_user == "second turn" {
                            let _ = second_started.send(());
                            wait_gate(&second_gate);
                            text_sse("second turn complete")
                        } else if messages.iter().any(|message| message["role"] == "tool") {
                            text_sse("parent finished without await")
                        } else {
                            tool_call_sse(
                                "late-start",
                                "delegate_start",
                                &json!({"role":"explore","task":"late child","model":"model-b"}),
                            )
                        };
                        write_chat_response(&mut stream, &body);
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let workspace = TempDir::new("late-child-workspace");
    std::fs::write(workspace.path.join("notes.txt"), "project evidence")
        .expect("workspace file writes");
    let config_dir = TempDir::new("late-child-config");
    let config = write_two_model_config(&config_dir, &endpoint, "NXA_STDIO_TEST_KEY");
    let base = write_exploration_base(&config_dir, &["model-b"]);
    let mut child = StdioChild::spawn(
        "late-child",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--base-config",
            base.to_str().expect("base config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    child.send_value(&request(
        "create-late-child",
        "session.create",
        json!({"model": "model-a", "helpers": true}),
    ));
    let created = child.wait_for_reply("create-late-child", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], true, "{created:?}");
    let first = submit(
        &mut child,
        "submit-first-child",
        &session,
        "start late child",
    );
    let first_events = collect_run_events(&mut child, &first);
    assert_eq!(
        first_events.last().expect("first terminal")["payload"]["outcome"],
        "completed"
    );
    assert!(first_events.iter().all(|event| {
        !matches!(
            event["payload"]["type"].as_str(),
            Some("child-completion" | "user-steered")
        )
    }));
    child_started_rx
        .recv_timeout(WAIT)
        .expect("child provider reached");

    let second = submit(&mut child, "submit-second-turn", &session, "second turn");
    second_started_rx
        .recv_timeout(WAIT)
        .expect("second turn provider reached");
    open_gate(&child_gate);
    child_done_rx
        .recv_timeout(WAIT)
        .expect("child provider replied");
    open_gate(&second_gate);
    let second_events = collect_run_events(&mut child, &second);
    assert_eq!(
        second_events.last().expect("second terminal")["payload"]["outcome"],
        "completed"
    );
    assert!(
        second_events.iter().all(|event| {
            !matches!(
                event["payload"]["type"].as_str(),
                Some("child-completion" | "user-steered")
            )
        }),
        "{second_events:?}"
    );
    let captured = requests.lock().expect("requests lockable").clone();
    assert_eq!(
        captured
            .iter()
            .filter(|request| request["model"] == "b-model")
            .count(),
        1
    );
    let second_request = captured
        .iter()
        .find(|request| {
            request["model"] == "a-model"
                && request["messages"].as_array().is_some_and(|messages| {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "user")
                        .and_then(|message| message["content"].as_str())
                        == Some("second turn")
                })
        })
        .expect("second turn provider request");
    assert!(
        !second_request["messages"]
            .to_string()
            .contains("late child evidence"),
        "late child output entered the subsequent turn: {second_request}"
    );
    assert!(
        child
            .next_frame_or_eof(Duration::from_millis(300))
            .is_none(),
        "late child output produced an unsolicited event or run"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    stop.store(true, Ordering::SeqCst);
    worker.join().expect("provider worker joins");
}
#[cfg(unix)]
#[test]
fn submit_skill_is_scoped_to_user_catalog_and_its_run() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("skill-scope-workspace");
    let config_dir = TempDir::new("skill-scope-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    for (root, marker) in [
        (config_dir.path.join("skills/review"), "USER_SKILL_MARKER"),
        (
            workspace.path.join(".agents/skills/review"),
            "PROJECT_SKILL_MARKER",
        ),
    ] {
        std::fs::create_dir_all(&root).expect("skill directory");
        std::fs::write(
            root.join("SKILL.md"),
            format!("---\nname: review\ndescription: Review changes\n---\n{marker}"),
        )
        .expect("skill body");
    }
    let mut child = spawn_live_child("skill-scope", &config, &workspace.path, &[]);
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-skill", "model-a");
    let rejected = send_reply(
        &mut child,
        "submit-project-skill",
        "submit",
        json!({
            "session": session,
            "request": "req-project-skill",
            "input": "no",
            "profile": "stdio-test",
            "skill": "project:review",
        }),
    );
    assert_eq!(rejected["reply"], "rejected", "{rejected:?}");
    assert_eq!(
        rejected["error"]["code"], "skill-unavailable",
        "{rejected:?}"
    );
    assert!(mock.models().is_empty());
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(200)) {
        panic!("rejected project skill started a frame: {frame:?}");
    }
    let accepted = send_reply(
        &mut child,
        "submit-user-skill",
        "submit",
        json!({
            "session": session,
            "request": "req-user-skill",
            "input": "use skill",
            "profile": "stdio-test",
            "skill": "user:review",
        }),
    );
    assert_eq!(accepted["reply"], "accepted", "{accepted:?}");
    let run = accepted["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);
    let follow_up = submit(&mut child, "submit-no-skill", &session, "follow up");
    finish_run(&mut child, &follow_up);
    let requests = mock.requests.lock().expect("requests lockable").clone();
    assert_eq!(requests.len(), 2);
    let first = requests[0].to_string();
    assert!(
        first.contains("USER_SKILL_MARKER") && !first.contains("PROJECT_SKILL_MARKER"),
        "selected user skill must reach only its run: {first}"
    );
    assert!(
        !requests[1].to_string().contains("USER_SKILL_MARKER"),
        "skill body must not leak into a later run"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(unix)]
#[test]
fn skills_catalog_and_preview_match_the_in_process_reader() {
    use nxa_tools::skills::SkillCatalog;

    let mut child = StdioChild::spawn("skills-catalog", &["--scripted-provider"], &[]);
    let home = child._home.path.clone();
    write_user_skill(&home, "review", "Review changes", "Private preview");
    child.handshake();

    let config_path = home.join("config/nxa/config.json");
    let catalog = SkillCatalog::for_user_config(Some(&config_path));

    child.send_value(&request("skills-list", "skills.list", json!({})));
    let reply = child.wait_for_reply("skills-list", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let expected = catalog
        .entries()
        .expect("in-process catalog")
        .into_iter()
        .map(|entry| json!({ "id": entry.id, "description": entry.description }))
        .collect::<Vec<_>>();
    assert_eq!(reply["result"]["entries"], json!(expected), "{reply:?}");

    child.send_value(&request(
        "skills-preview",
        "skills.preview",
        json!({ "skill": "user:review" }),
    ));
    let reply = child.wait_for_reply("skills-preview", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let expected = catalog.preview("user:review").expect("in-process preview");
    assert_eq!(reply["result"]["title"], expected.title, "{reply:?}");
    assert_eq!(reply["result"]["text"], "Private preview", "{reply:?}");
    assert_eq!(reply["result"]["truncated"], false, "{reply:?}");

    child.send_value(&request(
        "skills-invalid",
        "skills.preview",
        json!({ "skill": "not-an-id" }),
    ));
    let reply = child.wait_for_reply("skills-invalid", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["code"], "invalid-skill", "{reply:?}");

    child.send_value(&request(
        "skills-unknown",
        "skills.preview",
        json!({ "skill": "user:missing" }),
    ));
    let reply = child.wait_for_reply("skills-unknown", WAIT);
    assert_eq!(reply["reply"], "stale", "{reply:?}");
    assert_eq!(reply["error"]["code"], "unknown-skill", "{reply:?}");

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn project_complete_matches_the_shared_in_process_scan_and_jails() {
    let workspace = TempDir::new("project-complete-workspace");
    let outside = TempDir::new("project-complete-outside");
    std::fs::create_dir_all(workspace.path.join("src/nested")).expect("src tree");
    std::fs::write(workspace.path.join("src/main.rs"), "main").expect("main");
    std::fs::write(workspace.path.join("src/nested/deep.txt"), "deep").expect("deep");
    std::fs::write(workspace.path.join(".env"), "hidden").expect("hidden");
    std::fs::create_dir_all(workspace.path.join(".git")).expect("git dir");
    std::fs::write(workspace.path.join(".git/config"), "protected").expect("protected");
    std::fs::write(outside.path.join("secret.txt"), "secret").expect("outside");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside.path, workspace.path.join("escape"))
        .expect("outside symlink");

    let mut child = StdioChild::spawn(
        "project-complete",
        &[
            "--scripted-provider",
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[],
    );
    child.handshake();
    let root = workspace.path.canonicalize().expect("canonical workspace");

    for (id, prefix) in [
        ("complete-nested", "src/mai"),
        ("complete-hidden", ".env"),
        ("complete-excluded", ".git/"),
        ("complete-parent", "../x"),
        ("complete-absolute", "/etc"),
        ("complete-symlink", "escape/"),
    ] {
        child.send_value(&request(
            id,
            "project.complete",
            json!({ "prefix": prefix, "limit": 10 }),
        ));
        let reply = child.wait_for_reply(id, WAIT);
        assert_eq!(reply["reply"], "accepted", "{reply:?} for {prefix}");
        let expected = nxa_tools::project_complete::complete_project_paths(
            &root,
            prefix,
            nxa_tools::project_complete::MAX_RESULTS,
        );
        assert_eq!(
            reply["result"]["paths"],
            json!(expected.paths),
            "{prefix} differs from the shared scan"
        );
        assert_eq!(
            reply["result"]["truncated"], expected.truncated,
            "{prefix} truncation differs"
        );
        if matches!(prefix, "../x" | "/etc" | ".git/" | "escape/") {
            assert_eq!(reply["result"]["paths"], json!([]), "{prefix} escaped");
        }
    }

    for index in 0..4 {
        std::fs::write(workspace.path.join(format!("notes-{index}.txt")), "note").expect("note");
    }
    child.send_value(&request(
        "complete-limit",
        "project.complete",
        json!({ "prefix": "notes-", "limit": 2 }),
    ));
    let reply = child.wait_for_reply("complete-limit", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["paths"].as_array().map(Vec::len),
        Some(2),
        "{reply:?}"
    );
    assert_eq!(reply["result"]["truncated"], true, "{reply:?}");

    for index in 0..12 {
        std::fs::write(workspace.path.join(format!("cap-{index:02}.txt")), "cap")
            .expect("cap file");
    }
    child.send_value(&request(
        "complete-cap",
        "project.complete",
        json!({ "prefix": "cap-", "limit": 50 }),
    ));
    let reply = child.wait_for_reply("complete-cap", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["paths"].as_array().map(Vec::len),
        Some(nxa_tools::project_complete::MAX_RESULTS),
        "a limit above the maximum is capped: {reply:?}"
    );
    assert_eq!(reply["result"]["truncated"], true, "{reply:?}");

    for index in 0..1_050 {
        std::fs::write(workspace.path.join(format!("bulk-{index:04}.txt")), "bulk")
            .expect("bulk file");
    }
    child.send_value(&request(
        "complete-budget",
        "project.complete",
        json!({ "prefix": "bulk-", "limit": 10 }),
    ));
    let reply = child.wait_for_reply("complete-budget", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["truncated"], true,
        "the scan budget/entry bound reports truncation: {reply:?}"
    );
    assert!(
        reply["result"]["paths"]
            .as_array()
            .is_some_and(|paths| paths.len() <= nxa_tools::project_complete::MAX_RESULTS)
    );

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn stalled_stdout_teardown_reaps_owned_process_group() {
    let workspace = TempDir::new("session-tasks-stall-workspace");
    let pid_path = workspace.path.join("task.pid");
    let pid_text = pid_path.to_string_lossy().into_owned();
    let background = background_command_args(&pid_text);
    let script = move |request: &Value| {
        let last = request["messages"]
            .as_array()
            .and_then(|messages| messages.last())
            .cloned()
            .unwrap_or(Value::Null);
        if last["role"] == "tool" {
            return text_sse("done");
        }
        if last["role"] == "user"
            && last["content"]
                .as_str()
                .is_some_and(|text| text.contains("flood"))
        {
            return repeated_text_sse(200, 1024);
        }
        tool_call_sse("call-task", "host_exec", &background)
    };
    let fixture = spawn_task_child(
        "session-tasks-stall",
        &workspace,
        &[("NXA_STDIO_STALL_TIMEOUT_MS", "200")],
        script,
    );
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

    child.pause_reading();
    child.send_value(&request(
        "submit-flood",
        "submit",
        json!({
            "session": session,
            "request": "req-flood",
            "input": "flood",
            "profile": "stdio-test",
        }),
    ));
    assert_eq!(child.wait_exit(Duration::from_secs(8)).code(), Some(1));
    assert!(
        !process.alive(),
        "stalled stdout teardown must reap owned process groups before exit"
    );
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn mixed_legacy_strict_active_layers_preserve_default_and_cli_mode_rules() {
    let workspace = TempDir::new("mixed-strict-workspace");
    let root = workspace.path.to_str().expect("workspace path");
    let settings = TempDir::new("mixed-strict-settings");
    let base = settings.path.join("base.json");
    let overlay = settings.path.join("overlay.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
    )
    .unwrap();
    std::fs::write(
        &overlay,
        br#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
    )
    .unwrap();
    let base = base.to_str().expect("base path");
    let overlay = overlay.to_str().expect("overlay path");

    for (extra, expected) in [
        (Vec::new(), "development"),
        (vec!["--permission-mode", "strict"], "strict"),
    ] {
        let mut args = vec![
            "--base-config",
            base,
            "--config-overlay",
            overlay,
            "--tools-root",
            root,
            "--scripted-provider",
        ];
        args.extend(extra);
        let mut child = StdioChild::spawn("mixed-strict-ready", &args, &[]);
        child.send_value(&hello(1, 1));
        let ready = child.wait_for_kind("ready", WAIT);
        assert_eq!(ready["workspace"]["execution"], "local", "{ready:?}");
        assert_eq!(
            ready["execution"],
            json!({"backend": "local", "permission_mode": expected}),
            "{ready:?}"
        );
        child.close_stdin();
        assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    }

    for mode in ["development", "unrestricted"] {
        let output = startup_output(
            "mixed-strict-conflict",
            &[
                "--base-config",
                base,
                "--config-overlay",
                overlay,
                "--tools-root",
                root,
                "--network",
                "enabled",
                "--permission-mode",
                mode,
            ],
            &[],
        );
        assert_startup_failure(&output, "permission mode conflicts with strict tools");
    }
}
#[test]
fn launch_server_tools_default_does_not_enable_headless_tools() {
    let settings = TempDir::new("launch-server-tools");
    let base = settings.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"server_tools":"real"}}}"#,
    )
    .expect("base settings write");
    let mut child = StdioChild::spawn(
        "server-tools-disabled",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--scripted-provider",
        ],
        &[],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["workspace"]["root"], Value::Null);
    assert_eq!(ready["workspace"]["execution"], "local");
    assert_eq!(
        ready["execution"],
        json!({"backend": "none", "permission_mode": null})
    );
    child.send_value(&request("create-disabled", "session.create", json!({})));
    let created = child.wait_for_reply("create-disabled", WAIT);
    assert_eq!(created["reply"], "accepted", "{created:?}");
    assert_eq!(created["result"]["writable"], false, "{created:?}");
    assert_eq!(created["result"]["helpers"], false, "{created:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
