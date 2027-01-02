use super::*;

#[test]
fn read_only_submit_denies_mutation_without_an_approval_prompt() {
    let mut child = StdioChild::spawn("read-only", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create");
    child.send_value(&request(
        "plan",
        "submit",
        json!({
            "session": session,
            "request": "plan-request",
            "input": "approval",
            "profile": "default",
            "read_only": true,
        }),
    ));
    let mut accepted = false;
    let mut terminal = false;
    let mut denied = false;
    while !accepted || !terminal {
        let frame = child.next_frame(WAIT);
        if frame["kind"] == "reply" {
            assert_eq!(frame["id"], "plan");
            assert_eq!(frame["reply"], "accepted");
            accepted = true;
            continue;
        }
        assert_eq!(frame["session"], session);
        let payload = &frame["payload"];
        match payload["type"].as_str().expect("event type") {
            "approval-required" => panic!("read-only runs cannot prompt for approval"),
            "tool-started" => assert_ne!(payload["tool"], "host_write"),
            "tool-finished" if payload["outcome"]["status"] == "Denied" => {
                assert_eq!(payload["outcome"]["effect"], "NotStarted");
                denied = true;
            }
            "run-finished" => terminal = true,
            _ => {}
        }
    }
    assert!(denied);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn approval_denial_and_approval_reach_the_runtime() {
    let mut child = StdioChild::spawn("approval", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-approval");
    let denied_run = submit(&mut child, "submit-deny", &session, "deny-tool");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], denied_run);
    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();
    child.send_value(&request(
        "deny-1",
        "deny",
        json!({
            "request": "req-deny-1",
            "run": denied_run,
            "call": call,
            "approval": approval,
        }),
    ));
    assert_eq!(child.wait_for_reply("deny-1", WAIT)["reply"], "accepted");
    let mut denied_status = None;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "tool-finished" && event["payload"]["call"] == call {
            denied_status = event["payload"]["outcome"]["status"]
                .as_str()
                .map(str::to_owned);
        }
        if event["payload"]["type"] == "run-finished" {
            assert_eq!(event["payload"]["outcome"], "completed");
            break;
        }
    }
    assert_eq!(denied_status.as_deref(), Some("Denied"));

    let approved_run = submit(&mut child, "submit-approve", &session, "approve-tool");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], approved_run);
    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();
    child.send_value(&request(
        "approve-1",
        "approve",
        json!({
            "request": "req-approve-1",
            "run": approved_run,
            "call": call,
            "approval": approval,
        }),
    ));
    assert_eq!(child.wait_for_reply("approve-1", WAIT)["reply"], "accepted");
    let mut approved_status = None;
    loop {
        let event = child.wait_for_frame(WAIT, |frame| {
            frame.get("kind").and_then(Value::as_str) == Some("event")
        });
        if event["payload"]["type"] == "tool-finished" && event["payload"]["call"] == call {
            approved_status = event["payload"]["outcome"]["status"]
                .as_str()
                .map(str::to_owned);
        }
        if event["payload"]["type"] == "run-finished" {
            assert_eq!(event["payload"]["outcome"], "completed");
            break;
        }
    }
    assert_eq!(approved_status.as_deref(), Some("Succeeded"));
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[test]
fn resolved_approval_is_stale_and_finished_run_targets_are_finalized() {
    let mut child = StdioChild::spawn("stale-resolved", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-stale-resolved");
    let run = submit(&mut child, "submit-stale-resolved", &session, "eof-block");
    let notice = child.wait_for_event("approval-required", WAIT);
    assert_eq!(notice["run"], run);
    let approval = notice["payload"]["approval"]
        .as_str()
        .expect("approval")
        .to_owned();
    let call = notice["payload"]["call"].as_str().expect("call").to_owned();

    let fields = json!({
        "request": "req-resolved",
        "run": run,
        "call": call,
        "approval": approval,
    });
    let approved = send_reply(&mut child, "approve-resolved", "approve", fields.clone());
    assert_eq!(approved["reply"], "accepted", "{approved:?}");

    // The tool now blocks until cancellation, so the approval stays resolved
    // while the run is still active.
    let mut events = vec![child.wait_for_event("tool-started", WAIT)];
    assert_eq!(events[0]["payload"]["call"], call);

    let reapprove = send_reply(&mut child, "approve-again", "approve", fields.clone());
    assert_reply(&reapprove, "stale");
    let deny_resolved = send_reply(&mut child, "deny-resolved", "deny", fields.clone());
    assert_reply(&deny_resolved, "stale");

    let cancelled = send_reply(
        &mut child,
        "cancel-resolved",
        "cancel",
        json!({ "request": "req-cancel-resolved", "run": run }),
    );
    assert_eq!(cancelled["reply"], "accepted", "{cancelled:?}");
    loop {
        let frame = child.next_frame(WAIT);
        if frame.get("kind").and_then(Value::as_str) != Some("event") {
            continue;
        }
        let terminal = frame["payload"]["type"] == "run-finished";
        events.push(frame);
        if terminal {
            break;
        }
    }
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "cancelled",
        "{events:?}"
    );
    let started = events
        .iter()
        .filter(|event| {
            event["payload"]["type"] == "tool-started" && event["payload"]["call"] == call
        })
        .count();
    assert_eq!(started, 1, "a resolved approval must not dispatch twice");
    let finished: Vec<&Map<String, Value>> = events
        .iter()
        .filter(|event| {
            event["payload"]["type"] == "tool-finished" && event["payload"]["call"] == call
        })
        .collect();
    assert_eq!(finished.len(), 1, "{events:?}");
    assert_eq!(finished[0]["payload"]["outcome"]["status"], "Cancelled");

    // A finished run can still be addressed, and every decision reports
    // `finalized`; nothing is executed again.
    let finished_cancel = send_reply(
        &mut child,
        "finished-cancel",
        "cancel",
        json!({ "request": "req-finished-cancel", "run": run }),
    );
    assert_reply(&finished_cancel, "finalized");
    let finished_approve = send_reply(
        &mut child,
        "finished-approve",
        "approve",
        json!({
            "request": "req-finished-approve",
            "run": run,
            "call": call,
            "approval": approval,
        }),
    );
    assert_reply(&finished_approve, "finalized");
    let finished_deny = send_reply(
        &mut child,
        "finished-deny",
        "deny",
        json!({
            "request": "req-finished-deny",
            "run": run,
            "call": call,
            "approval": approval,
        }),
    );
    assert_reply(&finished_deny, "finalized");
    if let Some(frame) = child.next_frame_or_eof(Duration::from_millis(300)) {
        assert_ne!(
            frame.get("kind").and_then(Value::as_str),
            Some("event"),
            "a finalized target must not execute or emit again: {frame:?}"
        );
    }
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
