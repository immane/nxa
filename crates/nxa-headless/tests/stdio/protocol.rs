use super::*;

#[test]
fn unsupported_protocol_version_exits_three() {
    let mut child = StdioChild::spawn("version", &["--scripted-provider"], &[]);
    child.send_value(&hello(2, 2));
    let error = child.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "unsupported-version");
    assert_eq!(error["supported"]["min"], 1);
    assert_eq!(error["supported"]["max"], 1);
    assert_eq!(child.wait_exit(WAIT).code(), Some(3));
}
#[test]
fn missing_hello_times_out_with_exit_three() {
    let mut child = StdioChild::spawn(
        "timeout",
        &["--scripted-provider"],
        &[("NXA_STDIO_HELLO_TIMEOUT_MS", "100")],
    );
    assert_eq!(child.wait_exit(Duration::from_secs(5)).code(), Some(3));
}
#[test]
fn usage_errors_exit_two_with_empty_stdout() {
    let home = TempDir::new("usage");
    for args in [
        vec!["--stdio", "--unknown"],
        vec!["--stdio", "--config"],
        vec!["--stdio", "--network", "maybe"],
        vec!["--stdio", "--execution", "remote"],
        vec![
            "--stdio",
            "--execution",
            "container",
            "--execution",
            "local",
        ],
        vec!["--stdio", "--strict-tools", "--strict-tools"],
        vec!["--stdio", "--permission-mode"],
        vec!["--stdio", "--permission-mode", "Strict"],
        vec!["--stdio", "--permission-mode", "auto"],
        vec![
            "--stdio",
            "--permission-mode",
            "development",
            "--permission-mode",
            "development",
        ],
        vec!["--stdio", "--history", ".", "--history-default"],
        vec!["--stdio", "--history-default", "--history", "."],
    ] {
        let output = Command::new(bin())
            .args(&args)
            .env("HOME", &home.path)
            .env("XDG_CONFIG_HOME", home.path.join("config"))
            .env_remove("NXA_CONFIG")
            .output()
            .expect("binary runs");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}: no protocol output");
        let stderr = String::from_utf8(output.stderr).expect("stderr utf-8");
        assert!(stderr.contains("usage:"), "{args:?}: {stderr}");
    }
}
#[test]
fn frame_too_large_invalid_json_and_truncated_frames_fail_protocol() {
    {
        let mut child = StdioChild::spawn("too-large", &["--scripted-provider"], &[]);
        child.handshake();
        let mut huge = vec![b'x'; nxa_wire::MAX_FRAME_BYTES];
        huge.push(b'\n');
        child.send_raw(&huge);
        let error = child.wait_for_kind("protocol-error", WAIT);
        assert_eq!(error["code"], "frame-too-large");
        assert_eq!(child.wait_exit(WAIT).code(), Some(3));
    }
    {
        let mut child = StdioChild::spawn("invalid-json", &["--scripted-provider"], &[]);
        child.handshake();
        child.send_raw(b"not-json\n");
        let error = child.wait_for_kind("protocol-error", WAIT);
        assert_eq!(error["code"], "invalid-frame");
        assert_eq!(child.wait_exit(WAIT).code(), Some(3));
    }
    {
        let mut child = StdioChild::spawn("truncated", &["--scripted-provider"], &[]);
        child.handshake();
        child.send_raw(br#"{"v":1,"kind":"hello""#);
        child.close_stdin();
        let error = child.wait_for_kind("protocol-error", WAIT);
        assert_eq!(error["code"], "invalid-frame");
        assert_eq!(child.wait_exit(WAIT).code(), Some(3));
    }
}
#[test]
fn duplicate_in_flight_ids_and_unknown_operations_are_rejected() {
    let mut child = StdioChild::spawn("duplicate", &["--scripted-provider"], &[]);
    child.handshake();
    let first = serde_json::to_string(&request("duplicate-id", "session.create", json!({})))
        .expect("request encodes");
    let mut both = first.clone().into_bytes();
    both.push(b'\n');
    both.extend_from_slice(first.as_bytes());
    both.push(b'\n');
    child.send_raw(&both);
    let mut replies = Vec::new();
    while replies.len() < 2 {
        let reply = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("reply")
                && frame.get("id").and_then(Value::as_str) == Some("duplicate-id")
        });
        replies.push(reply);
    }
    let accepted = replies
        .iter()
        .filter(|reply| reply["reply"] == "accepted")
        .count();
    let duplicates = replies
        .iter()
        .filter(|reply| {
            reply
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                == Some("duplicate-request")
        })
        .count();
    assert_eq!(accepted, 1, "{replies:?}");
    assert_eq!(duplicates, 1, "{replies:?}");

    child.send_value(&request("unknown-id", "does.not.exist", json!({})));
    let reply = child.wait_for_reply("unknown-id", WAIT);
    assert_eq!(reply["reply"], "rejected");
    assert_eq!(reply["error"]["code"], "unsupported");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn stdin_eof_cancels_an_active_run_and_exits_zero() {
    let mut child = StdioChild::spawn("eof", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-eof");
    let _run = submit(&mut child, "submit-eof", &session, "eof-tool");
    let _notice = child.wait_for_event("approval-required", WAIT);
    child.close_stdin();
    assert_eq!(child.wait_exit(Duration::from_secs(8)).code(), Some(0));
    let mut finished = Vec::new();
    while let Some(frame) = child.next_frame_or_eof(Duration::from_secs(1)) {
        if frame.get("kind").and_then(Value::as_str) == Some("event")
            && frame["payload"]["type"] == "run-finished"
        {
            finished.push(frame);
        }
    }
    for event in finished {
        assert_ne!(
            event["payload"]["outcome"], "completed",
            "EOF must not fabricate a successful terminal event"
        );
    }
}
#[test]
fn stalled_stdout_is_detected_and_exits_one() {
    let mut child = StdioChild::spawn(
        "stall",
        &["--scripted-provider"],
        &[("NXA_STDIO_STALL_TIMEOUT_MS", "200")],
    );
    child.handshake();
    let session = create_session(&mut child, "create-stall");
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
    assert_eq!(child.wait_exit(Duration::from_secs(6)).code(), Some(1));
}
#[test]
fn unknown_run_targets_are_stale_and_replied_ids_can_be_reused() {
    let mut child = StdioChild::spawn("stale-unknown", &["--scripted-provider"], &[]);
    child.handshake();
    let _session = create_session(&mut child, "create-stale-unknown");
    let run = "run-never-started";
    let targets = [
        (
            "unknown-cancel",
            "cancel",
            json!({ "request": "req-unknown-cancel", "run": run }),
        ),
        (
            "unknown-approve",
            "approve",
            json!({
                "request": "req-unknown-approve",
                "run": run,
                "call": "call-unknown",
                "approval": "approval-unknown",
            }),
        ),
        (
            "unknown-deny",
            "deny",
            json!({
                "request": "req-unknown-deny",
                "run": run,
                "call": "call-unknown",
                "approval": "approval-unknown",
            }),
        ),
    ];
    for (id, op, fields) in targets {
        let reply = send_reply(&mut child, id, op, fields);
        assert_target_reply(&reply, "stale", "unknown-target");
    }
    assert!(
        child
            .next_frame_or_eof(Duration::from_millis(300))
            .is_none(),
        "stale targets must not start or emit anything"
    );

    // Reusing an id after its reply arrived is not a duplicate: the id is no
    // longer in flight and the new request is processed normally.
    child.send_value(&request("reused-id", "session.create", json!({})));
    let first = child.wait_for_reply("reused-id", WAIT);
    let first_session = session_of(&first);
    child.send_value(&request("reused-id", "session.create", json!({})));
    let second = child.wait_for_reply("reused-id", WAIT);
    let second_session = session_of(&second);
    assert_ne!(first_session, second_session, "{second:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn stdin_eof_while_a_tool_blocks_cancels_within_the_bound() {
    let mut child = StdioChild::spawn("eof-tool", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-eof-tool");
    let run = submit(&mut child, "submit-eof-tool", &session, "eof-block");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    let approved = approve_notice(&mut child, "approve-eof-tool", &notice);
    assert_eq!(approved, "accepted", "{notice:?}");
    let started = child.wait_for_event("tool-started", WAIT);
    let call = started["payload"]["call"]
        .as_str()
        .expect("tool call")
        .to_owned();

    let began = Instant::now();
    child.close_stdin();
    let bound = Duration::from_secs(7);
    let mut finished = Vec::new();
    let mut tool_succeeded = false;
    while let Some(frame) = child.next_frame_or_eof(bound.saturating_sub(began.elapsed())) {
        if frame.get("kind").and_then(Value::as_str) != Some("event") {
            continue;
        }
        if frame["payload"]["type"] == "run-finished" {
            finished.push(frame);
            continue;
        }
        if frame["payload"]["type"] == "tool-finished"
            && frame["payload"]["call"] == call
            && frame["payload"]["outcome"]["status"] == "Succeeded"
        {
            tool_succeeded = true;
        }
    }
    assert!(
        began.elapsed() < bound,
        "EOF reconciliation exceeded the 5 s bound plus margin"
    );
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    assert!(
        !tool_succeeded,
        "a blocked tool must never report success after EOF"
    );
    assert_eq!(
        finished.len(),
        1,
        "one terminal event expected: {finished:?}"
    );
    assert_eq!(finished[0]["payload"]["outcome"], "cancelled");
}
#[test]
fn invalid_utf8_from_the_client_is_an_invalid_frame() {
    let mut child = StdioChild::spawn("invalid-utf8", &["--scripted-provider"], &[]);
    child.handshake();
    child.send_raw(&[0xFF, 0xFE, b'\n']);
    let error = child.wait_for_kind("protocol-error", WAIT);
    assert_eq!(error["code"], "invalid-frame");
    assert_eq!(child.wait_exit(WAIT).code(), Some(3));
}
#[test]
fn too_many_pending_requests_reply_busy_once() {
    let marker = TempDir::new("hold-release");
    let marker_path = marker.path.join("release");
    let marker_arg = marker_path.to_str().expect("marker path");
    let mut child = StdioChild::spawn(
        "too-many",
        &["--scripted-provider"],
        &[("NXA_STDIO_TEST_HOLD_REQUESTS", marker_arg)],
    );
    child.handshake();
    let mut batch = Vec::new();
    for index in 1..=65 {
        let frame = request(
            &format!("hold-{index}"),
            "snapshot",
            json!({
                "request": format!("req-hold-{index}"),
                "run": "run-missing",
            }),
        );
        batch.extend_from_slice(
            serde_json::to_string(&frame)
                .expect("request encodes")
                .as_bytes(),
        );
        batch.push(b'\n');
    }
    child.send_raw(&batch);

    let busy = child.wait_for_frame(WAIT, |frame| {
        frame.get("kind").and_then(Value::as_str) == Some("reply")
            && frame.get("reply").and_then(Value::as_str) == Some("busy")
    });
    assert_eq!(busy["id"], "hold-65", "{busy:?}");
    assert_eq!(busy["error"]["code"], "too-many-requests", "{busy:?}");

    std::fs::write(&marker_path, b"release").expect("release marker");
    let mut answered = HashSet::new();
    while answered.len() < 64 {
        let reply = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("reply")
                && frame
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("hold-") && id != "hold-65")
        });
        let id = reply["id"].as_str().expect("reply id").to_owned();
        assert!(
            answered.insert(id.clone()),
            "request {id} received more than one reply"
        );
        assert_eq!(reply["reply"], "stale", "{reply:?}");
    }
    assert_eq!(answered.len(), 64);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
