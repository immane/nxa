use super::*;

#[test]
fn create_submit_events_and_snapshot_round_trip() {
    let mut child = StdioChild::spawn("run", &["--scripted-provider"], &[]);
    child.handshake();
    let session = create_session(&mut child, "create-1");
    let run = submit(&mut child, "submit-1", &session, "hello");

    let mut events = Vec::new();
    let mut approvals = 0;
    loop {
        let frame = child.next_frame(WAIT);
        if frame.get("kind").and_then(Value::as_str) == Some("event") {
            let event = frame.clone();
            if event["payload"]["type"] == "approval-required" {
                approvals += 1;
                let reply =
                    approve_notice(&mut child, &format!("approve-default-{approvals}"), &event);
                assert_eq!(reply, "accepted", "{event:?}");
            }
            let finished = event["payload"]["type"] == "run-finished";
            events.push(event);
            if finished {
                break;
            }
        }
    }
    let mut last = None;
    // The child merges a session's control and data events through one
    // ordered path, so raw arrival order is the runtime sequence order.
    for event in &events {
        assert_eq!(event["session"], session);
        assert_eq!(event["run"], run);
        let seq = event["seq"].as_u64().expect("event sequence");
        if let Some(previous) = last {
            assert!(
                seq > previous,
                "per-run sequence must increase: {seq} after {previous}"
            );
        }
        last = Some(seq);
    }
    assert_eq!(
        events.last().expect("terminal")["payload"]["type"],
        "run-finished"
    );
    assert_eq!(
        events.last().expect("terminal")["payload"]["outcome"],
        "completed"
    );

    child.send_value(&request(
        "snapshot-1",
        "snapshot",
        json!({
            "request": "req-snapshot-1",
            "run": run,
        }),
    ));
    let reply = child.wait_for_reply("snapshot-1", WAIT);
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    assert_eq!(reply["result"]["lifecycle"], "finalized");
    assert_eq!(reply["result"]["outcome"], "completed");
    assert_eq!(reply["result"]["session"], session);
    assert_eq!(reply["result"]["run"], run);
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
