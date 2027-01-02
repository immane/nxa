use super::*;
use crate::observation::*;
use nxa_core::{
    AssistantText, CallId, EffectState, Evidence, ExecutionStatus, RunId, ToolFinishedInfo,
    ToolOutcome, TurnId,
};

fn assert_stdout_hygiene(lines: &[String]) {
    assert!(!lines.is_empty());
    for line in lines {
        assert!(
            line.starts_with("rev=m0-test-1 "),
            "every stdout line carries the rev: {line}"
        );
        assert!(!line.contains('\x1b'), "no escape codes: {line}");
        assert!(
            !line.contains('\n') && !line.contains('\r'),
            "single line each: {line}"
        );
        assert!(!line.contains("FAKE"), "no banner leakage: {line}");
        for field in line.split(' ').skip(1) {
            let (key, value) = field.split_once('=').expect("key=value fields");
            assert!(!key.is_empty(), "empty key: {line}");
            assert_encoded_value(value, line);
        }
    }
}

/// Every value byte is either unreserved or the start of a complete
/// `%XX` escape; no raw separator or control byte can slip through.
fn assert_encoded_value(value: &str, line: &str) {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = value.get(index + 1..index + 3).expect("escape pair");
            assert!(
                pair.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "escape uses hex digits: {line}"
            );
            index += 3;
        } else {
            assert!(
                is_unreserved(bytes[index]),
                "unreserved byte required: {line}"
            );
            index += 1;
        }
    }
}

fn text_event(seq: u64, text: &str) -> RunEvent {
    let fragment = AssistantText::new(TurnId::new("t1-0").expect("valid turn"), "item-1", text)
        .expect("bounded fragment");
    RunEvent::new(
        SessionId::new("sess-headless-1").expect("valid session"),
        RunId::new("run-1").expect("valid run"),
        seq,
        EventPayload::AssistantTextDelta(fragment),
    )
}

#[test]
fn completed_path_executes_read_tool() {
    let report = run_task("hello").expect("completed script runs");
    assert_eq!(report.outcome, RunOutcome::Completed);
    assert_eq!(report.denied_calls, 0);
    assert_eq!(report.tool_started, 1);
    assert_eq!(report.tool_finished, 1);
    assert_eq!(report.exit_code, 0);
    assert!(!report.truncated, "small run fits the report budget");
    assert_stdout_hygiene(&report.lines);
    assert!(
        report
            .lines
            .last()
            .expect("result")
            .contains("outcome=completed")
    );
}

#[test]
fn real_runtime_data_saturation_marks_report_truncated() {
    block_on_with_shutdown(
        async {
            for (event_count, expected_truncated) in [(16, true), (4, false)] {
                const DATA_CAPACITY: usize = 8;
                let mut events: Vec<_> = (0..event_count)
                    .map(|index| nxa_core::ProviderEvent::TextDelta {
                        item_key: format!("item-{}", index % 2),
                        text: "x".to_owned(),
                    })
                    .collect();
                events.extend(stop_turn("end").into_iter().skip(1));
                let mut limits = Limits::m0_test();
                limits.event_data_capacity = DATA_CAPACITY;
                let (runtime, mut streams) =
                    build_runtime(limits, Arc::new(FakeProvider::new(vec![events])), vec![])
                        .expect("runtime");
                let submit = SubmitCommand::new(
                    RequestId::new("req-saturation").unwrap(),
                    SessionId::new("sess-saturation").unwrap(),
                    "test",
                    "m0-test",
                )
                .unwrap();
                let response = runtime.submit(submit).await;
                let run = response.run().expect("accepted run").clone();
                // Do not drain data until the real runtime has finalized, forcing
                // its bounded data channel to overflow independently of retention.
                tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        let (_, snapshot) = runtime
                            .get_snapshot(GetSnapshotCommand {
                                request: RequestId::new("req-poll").unwrap(),
                                run: run.clone(),
                            })
                            .await;
                        if snapshot
                            .is_some_and(|s| matches!(s.lifecycle(), RunLifecycle::Finalized(_)))
                        {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("run finalizes");
                assert_eq!(
                    finalized_snapshot_truncated(&runtime, &run, RunOutcome::Completed)
                        .await
                        .expect("finalized snapshot"),
                    expected_truncated,
                    "snapshot must reflect actual upstream loss"
                );
                let report = finish_run(&runtime, &mut streams, &run, Duration::from_secs(5))
                    .await
                    .expect("report");
                assert_eq!(report.outcome, RunOutcome::Completed);
                assert_eq!(report.truncated, expected_truncated);
                let text_count = report
                    .lines
                    .iter()
                    .filter(|line| line.contains("kind=text "))
                    .count();
                assert_eq!(text_count, event_count.min(DATA_CAPACITY));
                assert!(text_count < MAX_REPORT_EVENTS);
                assert!(report.lines.iter().map(String::len).sum::<usize>() < MAX_REPORT_BYTES);
            }
        },
        SHUTDOWN_TIMEOUT,
    )
    .unwrap();
}

#[test]
fn real_tool_outputs_exhausting_the_control_outbox_report_a_truncated_limit() {
    block_on_with_shutdown(
        async {
            let mut turn: Vec<_> = (0..8)
                .map(|index| {
                    nxa_core::ProviderEvent::ToolCallReady(
                        nxa_core::CallCandidate::new(
                            format!("item-{index}"),
                            format!("prov-ref-{index}"),
                            "host_read",
                            r#"{"path":"src"}"#,
                        )
                        .unwrap(),
                    )
                })
                .collect();
            turn.push(nxa_core::ProviderEvent::TurnFinished(
                nxa_core::TurnFinished::new(
                    nxa_core::FinishReason::ToolCalls,
                    nxa_core::Usage::new(None, None, nxa_core::UsageFinality::Final),
                    None,
                ),
            ));
            let mut limits = Limits::m0_test();
            limits.event_control_capacity = 4;
            let (runtime, mut streams) = build_runtime(
                limits,
                Arc::new(FakeProvider::new(vec![turn])),
                vec![ToolRegistration::read(Arc::new(FakeTool::oversized(
                    "host_read",
                    4 * Limits::M0_TEST_TOOL_OUTPUT_BYTES,
                )))],
            )
            .expect("runtime");
            let submit = SubmitCommand::new(
                RequestId::new("req-outbox").unwrap(),
                SessionId::new("sess-outbox").unwrap(),
                "test",
                "m0-test",
            )
            .unwrap();
            let run = runtime
                .submit(submit)
                .await
                .run()
                .expect("accepted run")
                .clone();
            // Both receivers stay paused until the real runtime finalizes.
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let (_, snapshot) = runtime
                        .get_snapshot(GetSnapshotCommand {
                            request: RequestId::new("req-poll").unwrap(),
                            run: run.clone(),
                        })
                        .await;
                    if snapshot.is_some_and(|s| matches!(s.lifecycle(), RunLifecycle::Finalized(_)))
                    {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("run finalizes");
            let report = finish_run(&runtime, &mut streams, &run, Duration::from_secs(5))
                .await
                .expect("report");
            assert_eq!(report.outcome, RunOutcome::LimitReached);
            assert_eq!(report.exit_code, 5);
            assert!(report.truncated, "outbox loss reaches the headless report");
            assert!(
                report
                    .lines
                    .last()
                    .expect("result line")
                    .contains("outcome=limit-reached")
            );
        },
        SHUTDOWN_TIMEOUT,
    )
    .unwrap();
}

#[test]
fn missing_snapshot_is_an_operation_error() {
    block_on_with_shutdown(
        async {
            let (runtime, _streams) = build_runtime(
                Limits::m0_test(),
                Arc::new(FakeProvider::new(vec![])),
                vec![],
            )
            .unwrap();
            let error = finalized_snapshot_truncated(
                &runtime,
                &RunId::new("run-unknown").unwrap(),
                RunOutcome::Completed,
            )
            .await
            .expect_err("unknown snapshot must not imply completeness");
            assert!(matches!(error, HeadlessError::Operation(_)));
            assert!(error.message().contains("completeness unknown"));
        },
        SHUTDOWN_TIMEOUT,
    )
    .unwrap();
}

#[test]
fn denial_path_has_no_tool_started_or_approval() {
    let report = run_task("deny: write it").expect("denial script runs");
    assert_eq!(report.outcome, RunOutcome::Completed);
    assert_eq!(report.tool_started, 0, "denied calls never start");
    assert_eq!(report.approval_required, 0, "no handler consumes approvals");
    assert_eq!(report.denied_calls, 1);
    assert_eq!(report.tool_finished, 1);
    let finished = report
        .lines
        .iter()
        .find(|line| line.contains("kind=tool-finished"))
        .expect("denial recorded");
    assert!(finished.contains("status=denied"), "{finished}");
    assert!(finished.contains("effect=not-started"), "{finished}");
    assert_eq!(report.exit_code, 3);
    assert_stdout_hygiene(&report.lines);
}

#[test]
fn refusal_path_maps_to_exit_one() {
    let report = run_task("refuse: no").expect("refusal script runs");
    assert_eq!(report.outcome, RunOutcome::Refused);
    assert_eq!(report.exit_code, 1);
    assert_stdout_hygiene(&report.lines);
}

#[test]
fn plan_mode_reads_but_denies_confirmation_tools() {
    // Automatic reads still execute under plan.
    let read = run_task_with_mode("hello", &HeadlessMode::plan()).expect("plan reads");
    assert_eq!(read.outcome, RunOutcome::Completed);
    assert_eq!(read.tool_started, 1);
    assert_eq!(read.denied_calls, 0);
    assert_eq!(read.exit_code, 0);

    // Confirmation-required writes are denied without prompting.
    let denied = run_task_with_mode("deny: write it", &HeadlessMode::plan()).expect("plan denies");
    assert_eq!(denied.outcome, RunOutcome::Completed);
    assert_eq!(denied.tool_started, 0, "denied calls never start");
    assert_eq!(denied.approval_required, 0, "plan never prompts");
    assert_eq!(denied.denied_calls, 1);
    assert_eq!(denied.exit_code, 3);
    assert_stdout_hygiene(&denied.lines);
}

#[test]
fn usage_and_operation_errors_map_to_distinct_exit_codes() {
    let usage = run_task("").err().expect("empty task is usage");
    assert!(usage.is_usage());
    assert_eq!(usage.exit_code(), 2);
    let oversize = run_task(&"x".repeat(nxa_core::commands::MAX_INPUT_BYTES + 1))
        .err()
        .expect("oversize task is usage");
    assert!(oversize.is_usage());
    assert_eq!(oversize.exit_code(), 2);
    let operation = HeadlessError::Operation("checked".to_owned());
    assert!(!operation.is_usage());
    assert_eq!(operation.exit_code(), 1);
    assert_eq!(operation.message(), "checked");
}

#[test]
fn runtime_registration_failure_is_a_normal_operation_error() {
    let duplicate = vec![
        ToolRegistration::read(Arc::new(FakeTool::read_only())),
        ToolRegistration::read(Arc::new(FakeTool::read_only())),
    ];
    let error = build_runtime(
        Limits::m0_test(),
        Arc::new(FakeProvider::new(vec![])),
        duplicate,
    )
    .err()
    .expect("duplicate registration is rejected");
    assert!(!error.is_usage());
    assert!(
        error.message().contains("duplicate tool registration"),
        "{error}"
    );
    assert_eq!(
        m0_tools().len(),
        3,
        "M0 composition registers distinct tools"
    );
}

#[test]
fn exit_code_mapping_covers_all_outcomes() {
    assert_eq!(exit_code_for(RunOutcome::Completed, 0), 0);
    assert_eq!(exit_code_for(RunOutcome::Completed, 2), 3);
    assert_eq!(exit_code_for(RunOutcome::Failed, 0), 1);
    assert_eq!(exit_code_for(RunOutcome::Refused, 0), 1);
    assert_eq!(exit_code_for(RunOutcome::Cancelled, 0), 4);
    assert_eq!(exit_code_for(RunOutcome::LimitReached, 0), 5);
    assert_eq!(EXIT_STDOUT_CLOSED, 6);
}

#[test]
fn watchdog_covers_run_duration_with_slack_not_a_fixed_minute() {
    let limits = Limits::m0_test();
    assert_eq!(limits.run_duration, Duration::from_secs(300));
    assert_eq!(
        watchdog_budget(limits.run_duration),
        Duration::from_secs(305)
    );
    assert!(watchdog_budget(limits.run_duration) > Duration::from_secs(60));
    assert_eq!(watchdog_budget(Duration::ZERO), WATCHDOG_SLACK);
}

#[test]
fn percent_encoding_keeps_unreserved_ascii_identity() {
    assert_eq!(sanitize("run-1_item.key~0"), "run-1_item.key~0");
    assert_eq!(sanitize("host_read"), "host_read");
}

#[test]
fn percent_encoding_escapes_controls_separators_and_percent() {
    let dirty = "a\x1bb\nc\rd=e f\"g%h#,";
    let clean = sanitize(dirty);
    assert_eq!(clean, "a%1Bb%0Ac%0Dd%3De%20f%22g%25h%23%2C");
    assert!(!clean.contains('\x1b'));
    assert!(!clean.contains(['\n', '\r', ' ', '=']));
}

#[test]
fn percent_encoding_roundtrips_every_byte_value() {
    // Byte-level round-trip: every possible byte survives encode/decode.
    let bytes: Vec<u8> = (0u8..=u8::MAX).collect();
    let encoded = percent_encode(&bytes);
    assert!(encoded.is_ascii());
    assert_eq!(
        percent_decode_bytes(encoded.as_bytes()).expect("byte roundtrip"),
        bytes
    );

    // Text round-trip: every basic code point U+0000..=U+00FF, plus
    // multi-byte scalars, survives the public string API.
    let text: String = (0u32..=0xFF).filter_map(char::from_u32).collect();
    assert_eq!(percent_decode(&sanitize(&text)).expect("roundtrip"), text);
    for scalar in text.chars() {
        let single = scalar.to_string();
        assert_eq!(
            percent_decode(&sanitize(&single)).expect("roundtrip"),
            single
        );
    }
}

#[test]
fn percent_encoding_roundtrips_text_samples() {
    for text in [
        "héllo 🌍 世界",
        "line\nbreak\ttab",
        "%25 already escaped",
        "a=b c",
        "",
    ] {
        assert_eq!(percent_decode(&sanitize(text)).expect("roundtrip"), text);
    }
}

#[test]
fn percent_decode_rejects_malformed_escapes_and_invalid_utf8() {
    assert_eq!(
        percent_decode("%"),
        Err(PercentDecodeError::MalformedEscape)
    );
    assert_eq!(
        percent_decode("%2"),
        Err(PercentDecodeError::MalformedEscape)
    );
    assert_eq!(
        percent_decode("%GG"),
        Err(PercentDecodeError::MalformedEscape)
    );
    assert_eq!(percent_decode("%FF"), Err(PercentDecodeError::InvalidUtf8));
    assert_eq!(percent_decode("%c3%a9").expect("lowercase hex"), "é");
}

fn terminal_event(seq: u64) -> RunEvent {
    RunEvent::new(
        SessionId::new("sess-headless-1").expect("valid session"),
        RunId::new("run-1").expect("valid run"),
        seq,
        EventPayload::RunFinished(
            RunFinished::new(
                RunOutcome::Completed,
                nxa_core::PersistenceState::Ephemeral,
                None,
            )
            .expect("terminal record builds"),
        ),
    )
}

fn tool_finished_event(seq: u64, content_len: usize) -> RunEvent {
    let outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownApplied,
        Evidence::HostObserved,
        "z".repeat(content_len),
        false,
    )
    .expect("bounded outcome builds");
    RunEvent::new(
        SessionId::new("sess-headless-1").expect("valid session"),
        RunId::new("run-1").expect("valid run"),
        seq,
        EventPayload::ToolFinished(ToolFinishedInfo {
            call: CallId::new("c1-0").expect("valid call"),
            outcome,
        }),
    )
}

#[test]
fn presentation_retention_stays_within_count_and_byte_caps() {
    let mut retention = Retention::new();
    for seq in 0..(MAX_REPORT_EVENTS as u64 + 8) {
        retention.retain(text_event(seq, "x"));
    }
    assert_eq!(retention.presentation.len(), MAX_REPORT_EVENTS);
    assert!(retention.mandatory.is_empty());
    assert!(retention.truncated);

    let mut retention = Retention::new();
    for seq in 0..5 {
        retention.retain(text_event(seq, &"y".repeat(65_000)));
    }
    assert!(
        retention.presentation.len() < 5,
        "byte budget bounds presentation"
    );
    assert!(retention.presentation_bytes <= MAX_REPORT_BYTES);
    assert!(retention.truncated);
}

#[test]
fn mandatory_control_records_survive_presentation_pressure() {
    let mut retention = Retention::new();
    for seq in 0..4 {
        retention.retain(text_event(seq, &"y".repeat(65_000)));
    }
    assert_eq!(retention.presentation.len(), 4);
    assert!(!retention.truncated);

    retention.retain(tool_finished_event(10, 65_000));
    assert_eq!(
        retention.mandatory.len(),
        1,
        "tool outcomes are never dropped"
    );
    assert!(retention.truncated, "eviction of presentation is visible");
    assert!(retention.presentation.len() < 4);
    assert!(
        retention.mandatory_bytes + retention.presentation_bytes <= MAX_REPORT_BYTES,
        "combined exact encoded memory stays bounded"
    );

    retention.retain(terminal_event(11));
    assert_eq!(retention.mandatory.len(), 2, "terminal is never dropped");
    assert!(!retention.over_limit);
}

#[test]
fn mandatory_overflow_is_an_explicit_limit_not_a_drop() {
    let mut retention = Retention::new();
    for seq in 0..(MAX_MANDATORY_EVENTS as u64 + 1) {
        retention.retain(terminal_event(seq));
    }
    assert!(
        retention.over_limit,
        "exceeding the mandatory reserve is explicit"
    );
    assert_eq!(retention.mandatory.len(), MAX_MANDATORY_EVENTS);
}

#[test]
fn run_finished_line_reports_error_category_without_debug() {
    let finished = RunFinished::new(
        RunOutcome::Failed,
        nxa_core::PersistenceState::Ephemeral,
        None,
    )
    .expect("terminal record builds")
    .with_error(
        nxa_core::AgentError::new(
            nxa_core::ErrorCategory::Protocol,
            "stream framing failed",
            nxa_core::RetryGuidance::DoNotRetry,
        )
        .expect("static message builds"),
    );
    let event = RunEvent::new(
        SessionId::new("sess-headless-1").expect("valid session"),
        RunId::new("run-1").expect("valid run"),
        7,
        EventPayload::RunFinished(finished),
    );
    let line = format_event(&event);
    assert!(line.contains("kind=run-finished"), "{line}");
    assert!(line.contains("error=protocol"), "{line}");
    assert!(line.contains("error-correlation=none"), "{line}");
    assert!(
        !line.contains("stream framing failed"),
        "message text is never echoed: {line}"
    );
}

#[test]
fn run_finished_line_exposes_only_safe_pre_redacted_correlation() {
    let mut correlation = CorrelationData::new();
    correlation
        .push("call", "c1-0")
        .expect("safe correlation pair");
    correlation
        .push("scope", "m0-test-grant")
        .expect("safe correlation pair");
    let error = nxa_core::AgentError::with_correlation(
        nxa_core::ErrorCategory::ToolFailure,
        "tool failed",
        correlation,
        nxa_core::RetryGuidance::DoNotRetry,
    )
    .expect("safe error builds");
    let finished = RunFinished::new(
        RunOutcome::Failed,
        nxa_core::PersistenceState::Ephemeral,
        None,
    )
    .expect("terminal record builds")
    .with_error(error);
    let event = RunEvent::new(
        SessionId::new("sess-headless-1").expect("valid session"),
        RunId::new("run-1").expect("valid run"),
        8,
        EventPayload::RunFinished(finished),
    );
    let line = format_event(&event);
    assert!(line.contains("error=tool-failure"), "{line}");
    assert!(
        line.contains("error-correlation=call%3Dc1-0%2Cscope%3Dm0-test-grant"),
        "{line}"
    );
    assert!(
        !line.contains("tool failed"),
        "message text is never echoed: {line}"
    );
}

#[test]
fn approval_line_shows_encoded_args_preview() {
    let notice = nxa_core::ApprovalNotice::new(
        nxa_core::ApprovalId::new("a1-0").expect("valid approval"),
        CallId::new("c1-0").expect("valid call"),
        "write dst",
        "m0-test-grant",
        Duration::from_secs(120),
    )
    .expect("notice builds")
    .with_args_preview(r#"{"path":"dst"}"#)
    .expect("bounded preview builds");
    let event = RunEvent::new(
        SessionId::new("sess-headless-1").expect("valid session"),
        RunId::new("run-1").expect("valid run"),
        3,
        EventPayload::ApprovalRequired(notice),
    );
    let line = format_event(&event);
    assert!(
        line.contains("args-preview=%7B%22path%22%3A%22dst%22%7D"),
        "{line}"
    );
    assert!(
        !line.contains(r#"{"path""#),
        "raw arguments are never emitted: {line}"
    );
}

#[test]
fn shutdown_timeout_bounds_wait_for_stuck_blocking_workers() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let started = Instant::now();
    block_on_with_shutdown(
        async move {
            tokio::task::spawn_blocking(move || {
                let _ = started_tx.send(());
                let _ = release_rx.recv();
            });
            // Wait (bounded) until the blocking worker reports that it is
            // parked, so teardown exercises a genuinely stuck worker
            // rather than a queued one.
            tokio::time::timeout(Duration::from_secs(5), started_rx)
                .await
                .expect("worker start signal arrives")
                .expect("worker start send succeeds");
        },
        Duration::from_millis(50),
    )
    .expect("runtime builds and future completes");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(45),
        "teardown waits the finite timeout: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "teardown never waits indefinitely: {elapsed:?}"
    );
    // Release the quarantined worker so this test leaves no live thread.
    release_tx.send(()).expect("worker still reachable");
}

struct ClosedPipe;

impl Write for ClosedPipe {
    fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "closed",
        ))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "closed",
        ))
    }
}

#[test]
fn broken_pipe_write_surfaces_as_error_not_panic() {
    let lines = vec!["rev=m0-test-1 type=result outcome=completed".to_owned()];
    let error = write_report_lines(&mut ClosedPipe, &lines).expect_err("broken pipe is an error");
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
}

#[test]
fn banner_self_identifies_fake_wiring() {
    assert!(FAKE_BANNER.contains("FAKE"));
    assert!(FAKE_BANNER.contains("TEST-ONLY"));
    assert!(FAKE_BANNER.contains("NO approval handler"));
}
