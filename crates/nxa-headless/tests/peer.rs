#![cfg(unix)]
#![forbid(unsafe_code)]
//! Real-child coverage for `nxa-headless --peer-stdio` (Task 26C/26D).
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const CHECK: &str = "transport.check.v1";

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_nxa-headless"))
}

fn run_raw(input: &str) -> Output {
    let mut child = Command::new(bin())
        .args(["--peer-stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("peer child starts");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input.as_bytes())
        .expect("transcript writes");
    child.wait_with_output().expect("peer child exits")
}

fn transcript(frames: &[Value]) -> String {
    frames.iter().map(|frame| format!("{frame}\n")).collect()
}

fn hello(required: &[&str], optional: &[&str], revisions: &[u64]) -> Value {
    json!({"v":2,"kind":"hello","revisions":revisions,"required":required,"optional":optional})
}
fn request(id: u64) -> Value {
    json!({"v":2,"kind":"request","id":id,"op":CHECK})
}
fn event(id: u64) -> Value {
    json!({"v":2,"kind":"event","id":id,"state":"started"})
}
fn callback(id: u64) -> Value {
    json!({"v":2,"kind":"callback","id":id})
}
fn reply(id: u64, status: &str) -> Value {
    json!({"v":2,"kind":"reply","id":id,"status":status})
}
fn result(id: u64) -> Value {
    json!({"v":2,"kind":"result","id":id})
}
fn cancel(id: u64) -> Value {
    json!({"v":2,"kind":"cancel","id":id})
}

fn frames(output: &Output) -> Vec<Value> {
    let text = std::str::from_utf8(&output.stdout).expect("stdout is UTF-8");
    assert!(
        text.is_empty() || text.ends_with('\n'),
        "frames end with LF: {text:?}"
    );
    text.lines()
        .map(|line| serde_json::from_str(line).expect("stdout frame is JSON"))
        .collect()
}

fn assert_ready(frame: &Value, expected: &[&str]) {
    assert_eq!(
        *frame,
        json!({
            "connection":frame["connection"],"epoch":1,
            "v":2,"kind":"ready","revision":2,"supported":expected,"granted":expected,
            "execution":{"backend":"none","permission_mode":null}
        })
    );
    let id = frame["connection"]
        .as_str()
        .expect("connection is a string");
    assert!(!id.is_empty() && id.len() <= 128, "bounded connection id");
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    );
}

#[test]
fn negotiation_grants_only_requested_transport_check_and_idle_eof_exits_zero() {
    for (required, optional) in [
        (&[CHECK][..], &["approval.decision.v1", "future.v1"][..]),
        (&[][..], &["future.v1"][..]),
        (&[][..], &[CHECK][..]),
    ] {
        let output = run_raw(&transcript(&[hello(required, optional, &[3, 2])]));
        assert_eq!(output.status.code(), Some(0), "idle EOF exits 0");
        let actual = frames(&output);
        assert_eq!(actual.len(), 1, "exactly one ready: {actual:?}");
        let expected: &[&str] = if required.contains(&CHECK) || optional.contains(&CHECK) {
            &[CHECK]
        } else {
            &[]
        };
        assert_ready(&actual[0], expected);
    }
}

#[test]
fn discovery_never_implies_runtime_or_unrequested_access() {
    for (required, op) in [
        (&[][..], CHECK),
        (&[CHECK][..], "run.submit"),
        (&[CHECK][..], "approval.decision.v1"),
    ] {
        let output = run_raw(&transcript(&[
            hello(required, &["profile.constraints.v1"], &[2]),
            json!({"v":2,"kind":"request","id":1,"op":op}),
        ]));
        assert_eq!(output.status.code(), Some(3));
        let actual = frames(&output);
        assert_eq!(actual.len(), 1);
        assert_ready(&actual[0], required);
    }
}

#[test]
fn handshake_refusals_send_one_static_frame_and_exit_three() {
    let cases = [
        (
            json!({"v":2,"kind":"hello","revisions":[2],"required":[CHECK],"optional":[CHECK]}),
            "invalid-hello",
        ),
        (hello(&["future.v1"], &[], &[2]), "unsupported-capability"),
        (hello(&[], &[], &[1, 3]), "unsupported-revision"),
    ];
    for (hello, code) in cases {
        let output = run_raw(&transcript(&[hello]));
        assert_eq!(output.status.code(), Some(3), "{code}");
        assert_eq!(
            frames(&output),
            vec![json!({"v":2,"kind":"refused","code":code})]
        );
    }
}

#[test]
fn duplicate_keys_and_malformed_post_ready_frames_are_protocol_errors() {
    let duplicate = "{\"v\":2,\"kind\":\"hello\",\"revisions\":[2],\"required\":[],\"required\":[],\"optional\":[]}\n";
    let output = run_raw(duplicate);
    assert_eq!(output.status.code(), Some(3));
    assert!(!frames(&output).iter().any(|frame| frame["kind"] == "ready"));

    let prefix = transcript(&[hello(&[CHECK], &[], &[2])]);
    for bad in [
        r#"{"v":2,"kind":"request","id":1,"id":1,"op":"transport.check.v1"}"#,
        r#"{"v":2,"kind":"request","id":1,"op":"transport.check.v1","extra":true}"#,
        r#"{"v":2,"kind":"request","id":0,"op":"transport.check.v1"}"#,
    ] {
        let output = run_raw(&format!("{prefix}{bad}\n"));
        assert_eq!(output.status.code(), Some(3), "{bad}");
        let actual = frames(&output);
        assert_eq!(actual.len(), 1, "no reply or resync for {bad}: {actual:?}");
        assert_ready(&actual[0], &[CHECK]);
    }

    let output = run_raw(&transcript(&[
        hello(&[CHECK], &[], &[2]),
        request(1),
        request(1),
    ]));
    assert_eq!(
        output.status.code(),
        Some(3),
        "request ids strictly increase"
    );
    let mut actual = frames(&output);
    assert_ready(&actual.remove(0), &[CHECK]);
    assert_eq!(actual, vec![event(1), callback(1)]);
}

#[test]
fn concurrent_requests_complete_out_of_order_and_cancel_states_hold() {
    let input = transcript(&[
        hello(&[CHECK], &[], &[2]),
        request(1),
        request(2),
        request(3),
        cancel(2),
        result(3),
        result(1),
        result(2),
        cancel(3),
        result(99),
        cancel(100),
    ]);
    let output = run_raw(&input);
    assert_eq!(output.status.code(), Some(0));
    let mut actual = frames(&output);
    assert_ready(&actual.remove(0), &[CHECK]);
    assert_eq!(
        actual,
        vec![
            event(1),
            callback(1),
            event(2),
            callback(2),
            event(3),
            callback(3),
            reply(2, "cancelled"),
            reply(3, "completed"),
            reply(1, "completed"),
            reply(2, "stale"),
            reply(3, "stale"),
            reply(99, "stale"),
            reply(100, "stale"),
        ]
    );
}

#[test]
fn ninth_outstanding_request_is_busy_and_resolved_work_exits_zero() {
    let mut input = vec![hello(&[CHECK], &[], &[2])];
    input.extend((1..=9).map(request));
    input.extend((1..=8).rev().map(result));
    let output = run_raw(&transcript(&input));
    assert_eq!(output.status.code(), Some(0));
    let mut actual = frames(&output);
    assert_ready(&actual.remove(0), &[CHECK]);
    let mut expected = Vec::new();
    for id in 1..=8 {
        expected.extend([event(id), callback(id)]);
    }
    expected.push(reply(9, "busy"));
    expected.extend((1..=8).rev().map(|id| reply(id, "completed")));
    assert_eq!(actual, expected);
}

#[test]
fn interrupted_eof_with_pending_work_exits_three_without_a_reply() {
    let output = run_raw(&transcript(&[hello(&[CHECK], &[], &[2]), request(1)]));
    assert_eq!(output.status.code(), Some(3));
    let mut actual = frames(&output);
    assert_ready(&actual.remove(0), &[CHECK]);
    assert_eq!(actual, vec![event(1), callback(1)]);
}

#[test]
fn non_piped_stdio_is_refused() {
    let output = Command::new(bin())
        .arg("--peer-stdio")
        .stdin(std::fs::File::open("Cargo.toml").unwrap())
        .output()
        .expect("peer starts");
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
}

#[test]
fn history_requires_exact_operator_binding_and_cannot_extend_the_check_profile() {
    let installation = "a".repeat(64);
    let args = [
        "--peer-history",
        "operator",
        &installation,
        "1",
        "/unused",
        "default",
        "demo",
        "1",
    ];
    for (index, invalid) in [
        (0, "--peer-stdio"),
        (1, ""),
        (2, "not-an-installation"),
        (3, "0"),
        (3, "9007199254740992"),
        (4, "relative"),
        (7, "0"),
    ] {
        let mut bad = args;
        bad[index] = invalid;
        let output = Command::new(bin()).args(bad).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{index}");
        assert!(output.stdout.is_empty());
    }
    let output = Command::new(bin())
        .args(args)
        .arg("--permission-mode")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let output = run_raw(&transcript(&[hello(&["history.revision.v1"], &[], &[2])]));
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(
        frames(&output),
        [json!({"v":2,"kind":"refused","code":"unsupported-capability"})]
    );
}
