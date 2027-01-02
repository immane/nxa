use super::*;

#[test]
fn local_reasoning_flag_controls_reasoning_events() {
    for (label, extra, expected) in [
        ("reasoning-off", Vec::new(), false),
        ("reasoning-on", vec!["--local-reasoning"], true),
    ] {
        let mut args = vec!["--scripted-provider"];
        args.extend(extra);
        let mut child = StdioChild::spawn(label, &args, &[]);
        child.handshake();
        let session = create_session(&mut child, &format!("create-{label}"));
        let run = submit(
            &mut child,
            &format!("submit-{label}"),
            &session,
            "reasoning",
        );
        let events = collect_run_events(&mut child, &run);
        let saw_reasoning = events
            .iter()
            .any(|event| event["payload"]["type"] == "assistant-reasoning");
        assert_eq!(
            saw_reasoning, expected,
            "{label} reasoning visibility must follow --local-reasoning"
        );
        assert_eq!(
            events.last().expect("terminal")["payload"]["outcome"],
            "completed",
            "{label} run still completes"
        );
        child.close_stdin();
        assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    }
}
#[cfg(unix)]
#[test]
fn diagnostics_log_flag_writes_private_file_and_reports_status() {
    use std::os::unix::fs::PermissionsExt;

    let directory = TempDir::new("diagnostics");
    let path = directory.path.join("runtime.log");
    let path_arg = path.to_str().expect("UTF-8 temporary path");
    let mut child = StdioChild::spawn(
        "diagnostics",
        &["--scripted-provider", "--diagnostics-log", path_arg],
        &[],
    );
    child.handshake();
    let session = create_session(&mut child, "create-diagnostics");
    let run = submit(&mut child, "submit-diagnostics", &session, "reasoning");
    collect_run_events(&mut child, &run);
    assert!(!diagnostics_status(&mut child, "status-diagnostics"));

    let metadata = std::fs::metadata(&path).expect("diagnostics log exists after the run");
    assert_eq!(metadata.permissions().mode() & 0o077, 0, "0600 log file");
    let text = std::fs::read_to_string(&path).expect("diagnostics log is text");
    assert!(text.contains("nxa-runtime:"), "{text}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(unix)]
#[test]
fn unwritable_diagnostics_log_reports_failure_but_the_run_completes() {
    let directory = TempDir::new("diagnostics-bad");
    let not_a_directory = directory.path.join("not-a-directory");
    std::fs::write(&not_a_directory, b"file").expect("placeholder file");
    let path = not_a_directory.join("runtime.log");
    let path_arg = path.to_str().expect("UTF-8 temporary path");
    let mut child = StdioChild::spawn(
        "diagnostics-bad",
        &["--scripted-provider", "--diagnostics-log", path_arg],
        &[],
    );
    child.handshake();
    let session = create_session(&mut child, "create-diagnostics-bad");
    let run = submit(&mut child, "submit-diagnostics-bad", &session, "reasoning");
    let events = collect_run_events(&mut child, &run);
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "completed",
        "a failed diagnostics sink never fails the run"
    );
    assert!(diagnostics_status(&mut child, "status-diagnostics-bad"));
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn session_without_model_accepts_create_and_rejects_submit_without_a_run() {
    let mut child = StdioChild::spawn("no-model", &[], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-no-model");
    child.send_value(&request(
        "submit-no-model",
        "submit",
        json!({
            "session": session,
            "request": "req-no-model",
            "input": "hello",
            "profile": "stdio-test",
        }),
    ));
    let reply = child.wait_for_reply("submit-no-model", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "invalid-input", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "no model configured: add a model",
        "{reply:?}"
    );
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        panic!("submit without a model produced a frame: {frame:?}");
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn scripted_provider_still_accepts_a_session_without_model() {
    let mut child = StdioChild::spawn("scripted-no-model", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-scripted-no-model");
    let run = submit(&mut child, "submit-scripted-no-model", &session, "hello");
    let mut approvals = 0;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
                && frame.get("run").and_then(Value::as_str) == Some(run.as_str())
        });
        if event["payload"]["type"] == "approval-required" {
            approvals += 1;
            let reply =
                approve_notice(&mut child, &format!("approve-scripted-{approvals}"), &event);
            assert_eq!(reply, "accepted", "{event:?}");
        }
        if event["payload"]["type"] == "run-finished" {
            assert_eq!(event["payload"]["outcome"], "completed", "{event:?}");
            break;
        }
    }
    assert!(approvals > 0, "the scripted run exercised its tool turn");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn submit_model_overrides_per_run_and_reaches_the_provider() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("model-workspace");
    let config_dir = TempDir::new("model-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "submit-model",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let (session, created) = create_session_with_model(&mut child, "create-model", "model-a");
    assert_eq!(created["result"]["model"], "model-a", "{created:?}");

    let first = submit_with_model(&mut child, "submit-a", &session, Some("model-a"));
    assert_eq!(first["reply"], "accepted", "{first:?}");
    assert_eq!(first["result"]["model"], "model-a", "{first:?}");
    let run = first["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    let second = submit_with_model(&mut child, "submit-b", &session, Some("model-b"));
    assert_eq!(second["reply"], "accepted", "{second:?}");
    assert_eq!(second["result"]["model"], "model-b", "{second:?}");
    let run = second["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    let default = submit_with_model(&mut child, "submit-default", &session, None);
    assert_eq!(default["reply"], "accepted", "{default:?}");
    assert_eq!(
        default["result"]["model"], "model-a",
        "a submit without model uses the session default"
    );
    let run = default["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);

    assert_eq!(
        mock.models(),
        vec![
            "a-model".to_owned(),
            "b-model".to_owned(),
            "a-model".to_owned()
        ],
        "each run reached the provider with its frozen model"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn onboarding_reloads_a_new_model_in_the_open_workspace_without_exposing_credentials() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("onboarding-workspace");
    let directory = TempDir::new("onboarding-config");
    let path = directory.path.join("config.json");
    let mut child = StdioChild::spawn(
        "onboarding",
        &[
            "--config",
            path.to_str().unwrap(),
            "--tools-root",
            workspace.path.to_str().unwrap(),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let session = create_session(&mut child, "initial");
    let missing = submit_with_model(&mut child, "missing", &session, None);
    assert_target_reply(&missing, "rejected", "no-model");
    write_two_model_config(&directory, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let reply = send_reply(&mut child, "refresh", "config.reload", json!({}));
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let text = Value::Object(reply).to_string();
    assert!(
        !text.contains("NXA_STDIO_TEST_KEY")
            && !text.contains("test-key")
            && !text.contains(&mock.endpoint)
    );
    assert!(mock.models().is_empty());
    let first = submit_with_model(&mut child, "first", &session, Some("model-b"));
    assert_eq!(first["reply"], "accepted", "{first:?}");
    finish_run(&mut child, first["result"]["run"].as_str().unwrap());
    assert_eq!(mock.models(), ["b-model"]);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn late_model_resolves_explicit_helpers_after_create_without_a_model() {
    let mock = MockChat::spawn_scripted(helper_script);
    let workspace = TempDir::new("late-helpers-workspace");
    std::fs::write(workspace.path.join("notes.txt"), "project evidence")
        .expect("workspace file writes");
    let config_dir = TempDir::new("late-helpers-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let base = write_exploration_base(&config_dir, &["model-b"]);
    let mut child = StdioChild::spawn(
        "late-helpers",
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
        "create-late",
        "session.create",
        json!({"helpers": true}),
    ));
    let created = child.wait_for_reply("create-late", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], true, "{created:?}");
    assert!(created["result"]["model"].is_null(), "{created:?}");
    assert!(mock.requests.lock().expect("requests lockable").is_empty());
    let reply = submit_with_model(&mut child, "submit-late", &session, Some("model-a"));
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(reply["result"]["model"], "model-a", "{reply:?}");
    finish_run(&mut child, reply["result"]["run"].as_str().expect("run"));
    let requests = mock.requests.lock().expect("requests lockable").clone();
    assert!(
        requests.iter().any(|request| request["model"] == "b-model"),
        "late model selection must let explicit Helpers resolve their child: {requests:?}"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn session_without_helpers_has_no_delegate_tools_and_reports_false() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("no-helpers-workspace");
    let config_dir = TempDir::new("no-helpers-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "no-helpers",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    child.send_value(&request(
        "create-no-helpers",
        "session.create",
        json!({"model": "model-a", "helpers": false}),
    ));
    let created = child.wait_for_reply("create-no-helpers", WAIT);
    let session = session_of(&created);
    assert_eq!(created["result"]["helpers"], false, "{created:?}");
    let reply = submit_with_model(&mut child, "submit-no-helpers", &session, None);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let run = reply["result"]["run"].as_str().expect("run").to_owned();
    finish_run(&mut child, &run);
    let requests = mock.requests.lock().expect("requests lockable").clone();
    let first = requests.first().expect("provider request");
    let names: Vec<&str> = first["tools"]
        .as_array()
        .expect("tool definitions")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert!(
        !names.iter().any(|name| name.starts_with("delegate_")),
        "helpers:false registers no delegation tools: {names:?}"
    );
    child.send_value(&request(
        "legacy-create",
        "session.create",
        json!({"model": "model-a"}),
    ));
    let legacy = child.wait_for_reply("legacy-create", WAIT);
    assert_eq!(legacy["result"]["helpers"], false, "{legacy:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));

    // Without a tools root there is no local project to explore, even when
    // the client asks for Helpers and scripted tools make creation possible.
    let bare_config_dir = TempDir::new("no-root-config");
    let bare_config =
        write_two_model_config(&bare_config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut bare = StdioChild::spawn(
        "no-helpers-root",
        &[
            "--config",
            bare_config.to_str().expect("config path"),
            "--scripted-provider",
        ],
        &[],
    );
    bare.handshake();
    bare.send_value(&request(
        "create-no-root",
        "session.create",
        json!({"model": "model-a", "helpers": true}),
    ));
    let created = bare.wait_for_reply("create-no-root", WAIT);
    session_of(&created);
    assert_eq!(created["result"]["helpers"], false, "{created:?}");
    bare.close_stdin();
    assert_eq!(bare.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn unknown_submit_model_is_rejected_without_a_run_or_request() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("unknown-model-workspace");
    let config_dir = TempDir::new("unknown-model-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = StdioChild::spawn(
        "unknown-model",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[("NXA_STDIO_TEST_KEY", "test-key")],
    );
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-unknown", "model-a");
    let reply = submit_with_model(
        &mut child,
        "submit-unknown",
        &session,
        Some("model-missing"),
    );
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "invalid-input", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "selected model is unknown",
        "{reply:?}"
    );
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        panic!("a rejected model must not start a run: {frame:?}");
    }
    thread::sleep(Duration::from_millis(100));
    assert!(
        mock.models().is_empty(),
        "a rejected model must not reach the provider"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn missing_submit_credential_is_authentication_and_starts_no_run() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("missing-credential-workspace");
    let config_dir = TempDir::new("missing-credential-config");
    let config = write_two_model_config(
        &config_dir,
        &mock.endpoint,
        "NXA_STDIO_TEST_MISSING_KEY_9F2C",
    );
    let mut child = StdioChild::spawn(
        "missing-credential",
        &[
            "--config",
            config.to_str().expect("config path"),
            "--tools-root",
            workspace.path.to_str().expect("workspace path"),
        ],
        &[],
    );
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-missing", "model-a");
    let reply = submit_with_model(&mut child, "submit-missing", &session, None);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "authentication", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "provider credential is unavailable",
        "{reply:?}"
    );
    assert_eq!(reply["error"]["retry"], "safe-to-retry", "{reply:?}");
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        panic!("a missing credential must not start a run: {frame:?}");
    }
    thread::sleep(Duration::from_millis(100));
    assert!(
        mock.models().is_empty(),
        "a missing credential must not reach the provider"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn disabled_provider_submit_is_rejected_without_run_or_request() {
    let mock = MockChat::spawn();
    let workspace = TempDir::new("disabled-provider-workspace");
    let config_dir = TempDir::new("disabled-provider-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut document: Value =
        serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    document["providers"][0]["enabled"] = json!(false);
    std::fs::write(&config, document.to_string()).unwrap();
    let mut child = spawn_live_child("disabled-provider", &config, &workspace.path, &[]);
    child.handshake();
    let session = create_session(&mut child, "create-disabled");
    let reply = submit_with_model(&mut child, "submit-disabled", &session, Some("model-a"));
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "invalid-input", "{reply:?}");
    assert_eq!(reply["error"]["code"], "model-unavailable", "{reply:?}");
    assert_eq!(
        reply["error"]["message"], "selected provider is disabled",
        "{reply:?}"
    );
    assert!(reply.get("result").is_none(), "{reply:?}");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(250)) {
        panic!("disabled provider started a frame: {frame:?}");
    }
    assert!(
        mock.models().is_empty(),
        "disabled provider must not be called"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn strict_policy_denies_write_and_rejects_model_switch_during_approval() {
    let mock = MockChat::spawn_scripted(|request| {
        let has_result = request["messages"]
            .as_array()
            .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
        if has_result {
            text_sse("done")
        } else {
            tool_call_sse(
                "write",
                "host_write",
                &json!({"path": "out.txt", "content": "changed"}),
            )
        }
    });
    let workspace = TempDir::new("strict-plan-workspace");
    std::fs::write(workspace.path.join("out.txt"), "before").expect("fixture file");
    let config_dir = TempDir::new("strict-plan-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut strict = spawn_live_child(
        "strict-policy",
        &config,
        &workspace.path,
        &["--strict-tools"],
    );
    strict.handshake();
    let (session, _) = create_session_with_model(&mut strict, "create-strict", "model-a");
    let run = submit(&mut strict, "submit-strict", &session, "write");
    let notice = strict.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);

    let busy = submit_with_model(&mut strict, "submit-switch-busy", &session, Some("model-b"));
    assert_eq!(busy["reply"], "busy", "{busy:?}");
    assert!(busy.get("result").is_none(), "{busy:?}");
    assert_eq!(
        mock.requests.lock().expect("requests lockable").len(),
        1,
        "a busy submission must not start inference"
    );

    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();
    strict.send_value(&request(
        "deny-strict",
        "deny",
        json!({
            "request": "req-deny-strict",
            "run": notice["run"],
            "call": call,
            "approval": approval,
        }),
    ));
    assert_eq!(
        strict.wait_for_reply("deny-strict", WAIT)["reply"],
        "accepted"
    );
    let events = collect_run_events(&mut strict, &run);
    let denied = |events: &[Map<String, Value>]| {
        events.iter().any(|event| {
            event["payload"]["type"] == "tool-finished"
                && event["payload"]["outcome"]["status"] == "Denied"
                && event["payload"]["outcome"]["effect"] == "NotStarted"
        })
    };
    assert!(denied(&events), "{events:?}");
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("out.txt")).expect("fixture file"),
        "before"
    );
    strict.close_stdin();
    assert_eq!(strict.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn config_get_returns_models_favourites_recents_without_secrets() {
    let directory = TempDir::new("config-get");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-get",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();
    child.send_value(&request("config-get-1", "config.get", json!({})));
    let reply = child.wait_for_reply("config-get-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let result = &reply["result"];
    assert_eq!(result["models"][0]["id"], "alpha-model-id", "{result:?}");
    assert_eq!(result["models"][1]["id"], "beta-model-id", "{result:?}");
    assert_eq!(result["favourites"][0], "alpha-model-id", "{result:?}");
    assert_eq!(result["recent"][0], "beta-model-id", "{result:?}");
    assert_eq!(result["providers"][0]["enabled"], true, "{result:?}");
    assert!(result["revision"].as_u64().is_some(), "{result:?}");

    let raw = child.last_raw_frame();
    // Report only which forbidden fixture matched, never its value or the
    // frame, so the assertion itself cannot echo a credential-shaped string.
    for (index, forbidden) in [
        ALPHA_ENDPOINT,
        BETA_ENDPOINT,
        ALPHA_STORED_REFERENCE,
        BETA_ENV_REFERENCE,
        "credential",
        "endpoint",
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            !raw.contains(forbidden),
            "config snapshot contains forbidden fixture #{index}"
        );
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn config_record_use_and_set_show_reasoning_persist_to_the_file() {
    let directory = TempDir::new("config-write");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-write",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();

    child.send_value(&request(
        "record-1",
        "config.record-use",
        json!({ "model": "alpha-model-id" }),
    ));
    let reply = child.wait_for_reply("record-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["recent"][0], "alpha-model-id",
        "the reply carries the updated snapshot"
    );
    assert!(reply["result"]["revision"].as_u64().unwrap_or(0) >= 1);
    let persisted = read_config(&path);
    assert_eq!(
        persisted["recent"][0], "alpha-model-id",
        "record-use updates the file on disk"
    );

    child.send_value(&request(
        "show-1",
        "config.set-show-reasoning",
        json!({ "show": true }),
    ));
    let reply = child.wait_for_reply("show-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(reply["result"]["show_reasoning"], true, "{reply:?}");
    let persisted = read_config(&path);
    assert_eq!(
        persisted["show_reasoning"], true,
        "set-show-reasoning persists"
    );

    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn config_record_use_survives_a_concurrent_external_edit() {
    let directory = TempDir::new("config-d4");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-d4",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();

    child.send_value(&request(
        "record-before-edit",
        "config.record-use",
        json!({ "model": "alpha-model-id" }),
    ));
    assert_eq!(
        child.wait_for_reply("record-before-edit", WAIT)["reply"],
        "accepted"
    );

    let mut edited = read_config(&path);
    edited["providers"]
        .as_array_mut()
        .expect("providers")
        .push(json!({
            "id": "gamma",
            "display_name": "Gamma",
            "adapter": "direct",
            "protocol": "chat_completions",
            "endpoint": "https://gamma-endpoint.invalid/v1",
            "credential": { "env": "GAMMA_ENV_REFERENCE" },
            "default_model": "gamma-model"
        }));
    edited["models"]
        .as_array_mut()
        .expect("models")
        .push(json!({
            "id": "gamma-model-id",
            "provider": "gamma",
            "name": "gamma-model"
        }));
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&edited).expect("edited config encodes"),
    )
    .expect("external edit writes");

    child.send_value(&request(
        "record-after-edit",
        "config.record-use",
        json!({ "model": "beta-model-id" }),
    ));
    let reply = child.wait_for_reply("record-after-edit", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert!(
        reply["result"]["providers"]
            .as_array()
            .expect("providers")
            .iter()
            .any(|provider| provider["id"] == "gamma"),
        "the D4 re-read keeps the concurrent provider: {reply:?}"
    );

    let persisted = read_config(&path);
    assert!(
        persisted["providers"]
            .as_array()
            .expect("providers")
            .iter()
            .any(|provider| provider["id"] == "gamma"),
        "the concurrent external edit survives the next record-use"
    );
    assert!(
        persisted["models"]
            .as_array()
            .expect("models")
            .iter()
            .any(|model| model["id"] == "gamma-model-id"),
        "the concurrent external model survives"
    );
    assert_eq!(
        persisted["recent"][0], "beta-model-id",
        "the later record-use is still persisted"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(unix)]
#[test]
fn unwritable_config_path_rejects_but_keeps_the_in_memory_change() {
    use std::os::unix::fs::PermissionsExt;

    let directory = TempDir::new("config-unwritable");
    let path = write_secret_config(&directory);
    let mut child = StdioChild::spawn(
        "config-unwritable",
        &["--config", path.to_str().expect("config path")],
        &[],
    );
    child.handshake();
    std::fs::set_permissions(&directory.path, std::fs::Permissions::from_mode(0o500))
        .expect("directory becomes read-only");

    child.send_value(&request(
        "record-unwritable",
        "config.record-use",
        json!({ "model": "alpha-model-id" }),
    ));
    let reply = child.wait_for_reply("record-unwritable", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["code"], "config-save-failed", "{reply:?}");
    assert_eq!(
        reply["result"]["recent"][0], "alpha-model-id",
        "the rejected reply still carries the in-memory snapshot"
    );

    child.send_value(&request("get-after-failure", "config.get", json!({})));
    let reply = child.wait_for_reply("get-after-failure", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(
        reply["result"]["recent"][0], "alpha-model-id",
        "the in-memory change is visible to the next config.get"
    );

    std::fs::set_permissions(&directory.path, std::fs::Permissions::from_mode(0o700))
        .expect("directory is writable again for cleanup");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn ready_reports_local_permission_modes() {
    let workspace = TempDir::new("ready-permission-modes");
    let root = workspace.path.to_str().expect("workspace path");
    for (extra, expected) in [
        (Vec::new(), "development"),
        (vec!["--strict-tools"], "strict"),
        (vec!["--permission-mode", "strict"], "strict"),
        (vec!["--permission-mode", "development"], "development"),
        (vec!["--permission-mode", "unrestricted"], "unrestricted"),
    ] {
        let mut args = vec!["--scripted-provider", "--tools-root", root];
        args.extend(extra);
        let mut child = StdioChild::spawn("ready-permission", &args, &[]);
        child.send_value(&hello(1, 1));
        let ready = child.wait_for_kind("ready", WAIT);
        assert_eq!(ready["workspace"]["execution"], "local");
        assert!(ready["workspace"]["root"].as_str().is_some(), "{ready:?}");
        assert_eq!(
            ready["execution"],
            json!({"backend": "local", "permission_mode": expected}),
            "{ready:?}"
        );
        child.close_stdin();
        assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    }
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn unrestricted_permission_mode_runs_native_tools_without_approvals() {
    let outside = TempDir::new("unrestricted-outside");
    let outside_file = outside.path.join("outside.txt");
    let outside_arg = outside_file.to_str().expect("outside path").to_owned();
    let mock = MockChat::spawn_scripted(move |request| {
        let tool_results = request["messages"]
            .as_array()
            .map(|messages| {
                messages
                    .iter()
                    .filter(|message| message["role"] == "tool")
                    .count()
            })
            .unwrap_or(0);
        match tool_results {
            0 => tool_call_sse(
                "write-outside",
                "host_write",
                &json!({"path": outside_arg, "content": "outside-written"}),
            ),
            1 => tool_call_sse(
                "exec-native",
                "host_exec",
                &json!({"argv": ["/bin/sh", "-c", "printf native-ok"]}),
            ),
            _ => text_sse("done"),
        }
    });
    let workspace = TempDir::new("unrestricted-workspace");
    let config_dir = TempDir::new("unrestricted-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = spawn_live_child(
        "unrestricted-native",
        &config,
        &workspace.path,
        &["--permission-mode", "unrestricted"],
    );
    child.handshake();
    let (session, created) =
        create_session_with_model(&mut child, "create-unrestricted", "model-a");
    assert_eq!(created["result"]["writable"], true, "{created:?}");
    let run = submit(&mut child, "submit-unrestricted", &session, "native");
    let events = collect_run_events(&mut child, &run);
    assert!(
        events
            .iter()
            .all(|event| event["payload"]["type"] != "approval-required"),
        "unrestricted mode must not request approval: {events:?}"
    );
    let finished: Vec<_> = events
        .iter()
        .filter(|event| event["payload"]["type"] == "tool-finished")
        .collect();
    assert_eq!(finished.len(), 2, "{events:?}");
    assert!(
        finished
            .iter()
            .all(|event| event["payload"]["outcome"]["status"] == "Succeeded"),
        "{events:?}"
    );
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "completed"
    );
    assert_eq!(
        std::fs::read_to_string(&outside_file).expect("outside file written"),
        "outside-written"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    let stderr = child.stderr();
    assert!(
        stderr.contains("permission_mode=unrestricted"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("SECURITY WARNING: unrestricted native execution"),
        "stderr: {stderr}"
    );
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn unrestricted_permission_mode_still_denies_read_only_mutations() {
    let workspace = TempDir::new("unrestricted-readonly-workspace");
    std::fs::write(workspace.path.join("out.txt"), "before").expect("fixture file");
    let mock = MockChat::spawn_scripted(|request| {
        let has_result = request["messages"]
            .as_array()
            .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
        if has_result {
            text_sse("done")
        } else {
            tool_call_sse(
                "write",
                "host_write",
                &json!({"path": "out.txt", "content": "changed"}),
            )
        }
    });
    let config_dir = TempDir::new("unrestricted-readonly-config");
    let config = write_two_model_config(&config_dir, &mock.endpoint, "NXA_STDIO_TEST_KEY");
    let mut child = spawn_live_child(
        "unrestricted-readonly",
        &config,
        &workspace.path,
        &["--permission-mode", "unrestricted"],
    );
    child.handshake();
    let (session, _) = create_session_with_model(&mut child, "create-readonly", "model-a");
    child.send_value(&request(
        "submit-readonly",
        "submit",
        json!({
            "session": session,
            "request": "req-readonly",
            "input": "write",
            "profile": "stdio-test",
            "read_only": true,
        }),
    ));
    let accepted = child.wait_for_reply("submit-readonly", WAIT);
    assert_eq!(accepted["reply"], "accepted", "{accepted:?}");
    let run = accepted["result"]["run"].as_str().expect("run").to_owned();
    let events = collect_run_events(&mut child, &run);
    assert!(
        events
            .iter()
            .all(|event| event["payload"]["type"] != "approval-required"),
        "read-only runs never prompt even under unrestricted mode: {events:?}"
    );
    assert!(
        events.iter().any(|event| {
            event["payload"]["type"] == "tool-finished"
                && event["payload"]["outcome"]["status"] == "Denied"
                && event["payload"]["outcome"]["effect"] == "NotStarted"
        }),
        "{events:?}"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("out.txt")).expect("fixture file"),
        "before"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
