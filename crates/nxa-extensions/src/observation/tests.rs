use super::*;
use nxa_core::{
    ApprovalId, AssistantText, CallId, ContextReductionMethod, EffectState, ErrorCategory,
    EventPayload, Evidence, ExecutionStatus, OutputLimitNotice, RequestId, RunFinished, RunId,
    SessionId, ToolFinishedInfo, ToolId, ToolOutcome, ToolStartedInfo, TurnId, Usage,
    UsageFinality,
};

fn run_event(seq: u64, payload: EventPayload) -> RunEvent {
    RunEvent::new(
        SessionId::new("session-one").unwrap(),
        RunId::new("run-one").unwrap(),
        seq,
        payload,
    )
}

fn started(seq: u64) -> RunEvent {
    run_event(
        seq,
        EventPayload::RunStarted {
            request: RequestId::new("request-one").unwrap(),
        },
    )
}

fn text(seq: u64) -> RunEvent {
    run_event(
        seq,
        EventPayload::AssistantTextDelta(
            AssistantText::new(
                TurnId::new("turn-one").unwrap(),
                "item-one",
                "private assistant text",
            )
            .unwrap(),
        ),
    )
}

fn approval(seq: u64) -> RunEvent {
    let notice = nxa_core::ApprovalNotice::new(
        ApprovalId::new("approval-one").unwrap(),
        CallId::new("call-one").unwrap(),
        "secret action summary",
        "secret scope summary",
        std::time::Duration::from_secs(30),
    )
    .unwrap();
    run_event(seq, EventPayload::ApprovalRequired(notice))
}

fn usage(seq: u64) -> RunEvent {
    run_event(
        seq,
        EventPayload::UsageUpdated(Usage::new(Some(3), None, UsageFinality::Provisional)),
    )
}

fn finished(seq: u64, outcome: RunOutcome) -> RunEvent {
    run_event(
        seq,
        EventPayload::RunFinished(
            RunFinished::new(outcome, nxa_core::PersistenceState::Ephemeral, None).unwrap(),
        ),
    )
}

#[test]
fn projection_filters_sensitive_payloads_and_keeps_contiguous_cursors() {
    let mut projection = Projection::new(7, "session-one", "run-one");
    let first = projection.project(7, &started(0)).unwrap();
    let ProjectionOutcome::Emitted(first) = first else {
        panic!("run started emits");
    };
    assert_eq!(first.cursor, 0);
    assert_eq!(first.kind, "run.started");
    assert_eq!(
        projection.project(7, &text(1)).unwrap(),
        ProjectionOutcome::Filtered
    );
    let second = projection.project(7, &usage(2)).unwrap();
    let ProjectionOutcome::Emitted(second) = second else {
        panic!("usage emits");
    };
    assert_eq!(second.cursor, 1);
    assert_eq!(second.detail["input"], 3);
    assert_eq!(second.detail["output"], Value::Null);
    assert_eq!(second.detail["finality"], "provisional");
    let third = projection.project(7, &approval(3)).unwrap();
    let ProjectionOutcome::Emitted(third) = third else {
        panic!("approval emits indicator");
    };
    assert_eq!(third.cursor, 2);
    assert_eq!(third.detail, json!({ "pending": true }));
    let serialized = serde_json::to_string(&third.to_json()).unwrap();
    assert!(!serialized.contains("private assistant text"));
    assert!(!serialized.contains("secret action summary"));
    assert!(!serialized.contains("secret scope summary"));
    assert!(!serialized.contains("approval-one"));
    let terminal = projection
        .project(7, &finished(4, RunOutcome::Completed))
        .unwrap();
    let ProjectionOutcome::Emitted(terminal) = terminal else {
        panic!("terminal emits");
    };
    assert_eq!(terminal.cursor, 3);
    assert_eq!(terminal.kind, "run.finished");
    assert_eq!(terminal.detail["outcome"], "completed");
    assert!(terminal.terminal);
    assert_eq!(
        projection.project(7, &finished(5, RunOutcome::Completed)),
        Err(ProjectionError::AfterTerminal)
    );
    assert_eq!(
        projection.project(8, &text(5)),
        Err(ProjectionError::WrongEpoch)
    );
    let wrong = RunEvent::new(
        SessionId::new("session-one").unwrap(),
        RunId::new("run-two").unwrap(),
        5,
        EventPayload::UsageUpdated(Usage::new(Some(1), Some(1), UsageFinality::Final)),
    );
    assert_eq!(
        projection.project(7, &wrong),
        Err(ProjectionError::WrongTarget)
    );
}

fn lifecycle_sample() -> Vec<(RunEvent, &'static str)> {
    let turn = TurnId::new("turn-one").unwrap();
    let tool = ToolId::new("host_write", nxa_core::M0_REVISION).unwrap();
    let call = CallId::new("call-secret").unwrap();
    let child = nxa_core::provider::ChildCompletion::new(
        RunId::new("run-one").unwrap(),
        RequestId::new("secret-job").unwrap(),
        nxa_core::provider::ChildStatus::Completed,
        "secret child result".into(),
        false,
    )
    .unwrap();
    let outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownApplied,
        Evidence::HostObserved,
        "secret tool result",
        false,
    )
    .unwrap();
    let payloads = [
        (
            EventPayload::UserSteered {
                request: RequestId::new("secret-request").unwrap(),
                text: "secret steering text".into(),
            },
            "run.steered",
        ),
        (EventPayload::ChildDelivered(child), "task.delivered"),
        (
            EventPayload::ModelRequestFinished {
                turn: turn.clone(),
                response_validated: true,
            },
            "model.finished",
        ),
        (
            EventPayload::ModelResponseDiscarded {
                turn: turn.clone(),
                output_limit: Some(OutputLimitNotice::Text),
                retry: true,
            },
            "model.discarded",
        ),
        (
            EventPayload::ModelRequestRetrying {
                turn,
                attempt: 1,
                max_attempts: 2,
                delay_seconds: 3,
                category: ErrorCategory::Timeout,
            },
            "model.retrying",
        ),
        (
            EventPayload::ToolStarted(ToolStartedInfo {
                call: call.clone(),
                tool,
                args_preview: Some("secret args preview".into()),
            }),
            "tool.started",
        ),
        (
            EventPayload::ToolFinished(ToolFinishedInfo { call, outcome }),
            "tool.finished",
        ),
    ];
    payloads
        .into_iter()
        .enumerate()
        .map(|(seq, (payload, kind))| (run_event(seq as u64 + 1, payload), kind))
        .collect()
}

#[test]
fn lifecycle_projection_is_opted_in_redacted_and_guarded() {
    let epoch = 7;
    let mut base = Projection::new(epoch, "session-one", "run-one");
    let mut opted = Projection::lifecycle(epoch, "session-one", "run-one");
    for projection in [&mut base, &mut opted] {
        assert!(matches!(
            projection.project(epoch, &started(0)),
            Ok(ProjectionOutcome::Emitted(_))
        ));
    }
    for (seq, (event, kind)) in lifecycle_sample().into_iter().enumerate() {
        assert_eq!(
            base.project(epoch, &event).unwrap(),
            ProjectionOutcome::Filtered
        );
        let ProjectionOutcome::Emitted(projected) = opted.project(epoch, &event).unwrap() else {
            panic!("{kind} emits");
        };
        assert_eq!(projected.kind, kind);
        assert_eq!(projected.cursor, seq as u64 + 1);
        assert_eq!(
            projected.detail,
            if kind.starts_with("model.") {
                json!({ "turn": "turn-one" })
            } else {
                json!({})
            }
        );
        let serialized = serde_json::to_string(&projected.to_json()).unwrap();
        assert!(!serialized.contains("secret"), "{kind} leaked secret data");
        if seq == 0 {
            assert_eq!(
                opted.project(epoch, &event).unwrap(),
                ProjectionOutcome::Duplicate
            );
        }
    }
    let next = usage(9);
    assert_eq!(opted.project(epoch, &next), Err(ProjectionError::SourceGap));
    let error = nxa_core::AgentError::new(
        ErrorCategory::Unavailable,
        "secret adapter failure",
        nxa_core::RetryGuidance::DoNotRetry,
    )
    .unwrap();
    let terminal_event = run_event(
        8,
        EventPayload::RunFinished(
            RunFinished::new(
                RunOutcome::Failed,
                nxa_core::PersistenceState::Ephemeral,
                None,
            )
            .unwrap()
            .with_error(error),
        ),
    );
    let ProjectionOutcome::Emitted(terminal) = opted.project(epoch, &terminal_event).unwrap()
    else {
        panic!("terminal emits");
    };
    assert_eq!(terminal.cursor, 8);
    assert!(terminal.terminal);
    assert_eq!(terminal.detail["error"], "run failed");
    assert!(
        !serde_json::to_string(&terminal.to_json())
            .unwrap()
            .contains("secret adapter failure")
    );
    assert_eq!(
        opted.project(epoch, &next),
        Err(ProjectionError::AfterTerminal)
    );
}

#[test]
fn independent_v1_lifecycle_fixture_matches_projector_and_omits_from_legacy() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../extensions/protocol/fixtures/independent-v1.json"
    ))
    .expect("independent-v1 fixture is JSON");
    assert_eq!(fixture["version"], 1);
    assert_eq!(fixture["stream"], "independent-v1");
    let epoch = fixture["epoch"].as_u64().expect("epoch");
    assert_eq!(epoch, 7);
    assert_eq!(fixture["session"], "session-one");
    assert_eq!(fixture["run"], "run-one");
    let cases = fixture["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 8);

    let mut events: Vec<RunEvent> = lifecycle_sample()
        .into_iter()
        .map(|(event, _)| event)
        .collect();
    let turn = TurnId::new("turn-one").unwrap();
    events.push(run_event(
        8,
        EventPayload::ModelRequestStarted {
            turn,
            purpose: nxa_core::ModelRequestPurpose::Task,
            estimated_input_tokens: Some(12),
            raw_estimated_input_tokens: Some(12),
            estimate_scale_millis: 1,
            context_window_tokens: Some(4096),
            context_trigger_percent: 80,
            context_target_percent: 50,
            compaction_strategy: nxa_core::ContextCompactionStrategy::Summarize,
            max_output_tokens: Some(512),
            projected_tool_outputs: 1,
        },
    ));

    let mut opted = Projection::lifecycle(epoch, "session-one", "run-one");
    let mut legacy = Projection::new(epoch, "session-one", "run-one");
    let initial = started(0);
    assert!(matches!(
        opted.project(epoch, &initial),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    assert!(matches!(
        legacy.project(epoch, &initial),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    for (index, (event, case)) in events.iter().zip(cases).enumerate() {
        assert_eq!(
            case["legacy"], "filtered",
            "fixture must require legacy omission"
        );
        assert_eq!(
            legacy.project(epoch, event).unwrap(),
            ProjectionOutcome::Filtered,
            "legacy projection must omit {}",
            case["kind"]
        );
        let ProjectionOutcome::Emitted(projected) = opted.project(epoch, event).unwrap() else {
            panic!("independent lifecycle projection omitted {}", case["kind"]);
        };
        assert_eq!(projected.kind, case["kind"].as_str().expect("fixture kind"));
        assert!(!projected.terminal);
        let actual = projected.to_json();
        assert_eq!(actual, case["expected"]);
        assert_eq!(actual["terminal"], false);
        assert_eq!(actual["cursor"], index as u64 + 1);
        assert_eq!(actual["source_sequence"], index as u64 + 1);
        let serialized = serde_json::to_string(&actual).unwrap();
        assert!(
            !serialized.to_lowercase().contains("secret"),
            "{} leaked sensitive data: {serialized}",
            case["kind"]
        );
        for sensitive in case["sensitive"].as_array().expect("sensitive list") {
            let sensitive = sensitive.as_str().expect("sensitive string");
            assert!(
                !serialized.contains(sensitive),
                "{} leaked {sensitive:?}: {serialized}",
                case["kind"]
            );
        }
    }
    let next = usage(9);
    let ProjectionOutcome::Emitted(legacy_usage) = legacy.project(epoch, &next).unwrap() else {
        panic!("legacy projection resumes after filtered lifecycle events");
    };
    assert_eq!(legacy_usage.kind, "usage.updated");
    assert_eq!(legacy_usage.cursor, 1);
    assert_eq!(legacy_usage.source_sequence, 9);
}

#[test]
fn projection_rejects_conflicting_duplicates_and_source_gaps() {
    let mut filtered = Projection::new(1, "session-one", "run-one");
    assert_eq!(
        filtered.project(1, &text(0)).unwrap(),
        ProjectionOutcome::Filtered
    );
    let different_text = run_event(
        0,
        EventPayload::AssistantTextDelta(
            AssistantText::new(
                TurnId::new("turn-one").unwrap(),
                "item-one",
                "different private text",
            )
            .unwrap(),
        ),
    );
    assert_eq!(
        filtered.project(1, &different_text),
        Err(ProjectionError::ConflictingDuplicate)
    );
    let mut fresh = Projection::new(1, "session-one", "run-one");
    assert_eq!(fresh.project(1, &usage(1)), Err(ProjectionError::SourceGap));
    let mut projection = Projection::new(1, "session-one", "run-one");
    let first = usage(0);
    assert!(matches!(
        projection.project(1, &first),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    assert_eq!(
        projection.project(1, &first).unwrap(),
        ProjectionOutcome::Duplicate
    );
    let conflicting = run_event(
        0,
        EventPayload::UsageUpdated(Usage::new(Some(9), None, UsageFinality::Provisional)),
    );
    assert_eq!(
        projection.project(1, &conflicting),
        Err(ProjectionError::ConflictingDuplicate)
    );
    assert_eq!(
        projection.project(1, &usage(2)),
        Err(ProjectionError::SourceGap)
    );
    assert!(matches!(
        projection.project(1, &usage(1)),
        Ok(ProjectionOutcome::Emitted(_))
    ));
}

#[test]
fn stalled_subscriber_gets_explicit_gap_while_fast_subscriber_stays_contiguous() {
    let mut hub =
        ProjectionHub::with_limits(Projection::new(3, "session-one", "run-one"), 2, 2, 4096);
    let slow = hub.subscribe().unwrap();
    let fast = hub.subscribe().unwrap();
    assert_eq!(hub.subscribe(), Err(LossReason::Overflow));
    assert!(matches!(
        hub.publish(3, &started(0)),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    assert!(matches!(
        hub.publish(3, &usage(1)),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    assert!(matches!(hub.poll(fast), PollOutcome::Next(event) if event.cursor == 0));
    assert!(matches!(hub.poll(fast), PollOutcome::Next(event) if event.cursor == 1));
    assert_eq!(hub.poll(fast), PollOutcome::Empty);
    // Slow subscriber has not drained its two-slot queue.
    assert!(matches!(
        hub.publish(3, &approval(2)),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    assert_eq!(hub.poll(slow), PollOutcome::Gap(LossReason::Overflow));
    assert!(matches!(hub.poll(fast), PollOutcome::Next(event) if event.cursor == 2));
    assert!(matches!(
        hub.publish(3, &finished(3, RunOutcome::Completed)),
        Ok(ProjectionOutcome::Emitted(event)) if event.terminal && event.cursor == 3
    ));
    assert!(matches!(hub.poll(fast), PollOutcome::Next(event) if event.terminal));
    hub.cancel_all();
    assert_eq!(hub.poll(fast), PollOutcome::Gap(LossReason::Cancelled));
    assert!(matches!(
        hub.publish(3, &finished(4, RunOutcome::Completed)),
        Err(ProjectionError::Closed)
    ));
}

#[test]
fn source_gap_invalidates_all_live_queues_but_foreign_epochs_do_not() {
    let mut hub = ProjectionHub::new(3, "session-one", "run-one");
    let fast = hub.subscribe().unwrap();
    let slow = hub.subscribe().unwrap();
    hub.publish(3, &started(0)).unwrap();
    assert_eq!(hub.publish(4, &usage(1)), Err(ProjectionError::WrongEpoch));
    assert!(matches!(hub.poll(fast), PollOutcome::Next(e) if e.cursor == 0));
    assert_eq!(hub.publish(3, &usage(2)), Err(ProjectionError::SourceGap));
    for id in [fast, slow] {
        assert_eq!(hub.poll(id), PollOutcome::Gap(LossReason::Closed));
    }
    assert_eq!(hub.subscribe(), Err(LossReason::Closed));
    assert_eq!(hub.publish(3, &usage(1)), Err(ProjectionError::Closed));
}

#[test]
fn detached_observer_does_not_consume_another_readers_terminal() {
    let mut hub = ProjectionHub::new(3, "session-one", "run-one");
    let detached = hub.subscribe().unwrap();
    let remaining = hub.subscribe().unwrap();
    hub.publish(3, &started(0)).unwrap();
    hub.unsubscribe(detached);
    let replacement = hub.subscribe().unwrap();
    hub.publish(3, &finished(1, RunOutcome::Completed)).unwrap();
    assert_eq!(hub.subscribe(), Err(LossReason::Closed));
    assert_eq!(
        hub.publish(3, &usage(2)),
        Err(ProjectionError::AfterTerminal)
    );
    assert_eq!(hub.poll(detached), PollOutcome::Unknown);
    assert!(matches!(hub.poll(replacement), PollOutcome::Next(e) if e.terminal && e.cursor == 1));
    assert!(matches!(hub.poll(remaining), PollOutcome::Next(e) if e.cursor == 0));
    assert!(matches!(hub.poll(remaining), PollOutcome::Next(e) if e.terminal && e.cursor == 1));
    assert_eq!(hub.poll(remaining), PollOutcome::Empty);
}

fn cursor() -> ObservationCursor {
    ObservationCursor {
        epoch: 5,
        session: "session-one".into(),
        run: "run-one".into(),
        next_cursor: 2,
        last_source_sequence: Some(4),
        terminal_outcome: None,
        terminal_source_sequence: None,
    }
}

fn snapshot() -> SnapshotObservation {
    SnapshotObservation {
        epoch: 5,
        session: "session-one".into(),
        run: "run-one".into(),
        last_sequence: Some(4),
        lifecycle: "active",
        outcome: None,
        content_truncated: false,
        pending_approvals: 0,
    }
}

#[test]
fn reconnect_requires_snapshot_and_never_fabricates_events() {
    assert_eq!(
        reconcile_reconnect(true, 5, "session-one", "run-one", &cursor(), None, &[],),
        ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-required"
        }
    );
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&snapshot()),
            &[],
        ),
        ReconcileDecision::Continue { next_cursor: 2 }
    );
    let mut terminal = snapshot();
    terminal.lifecycle = "finalized";
    terminal.outcome = Some("completed".into());
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&terminal),
            &[],
        ),
        ReconcileDecision::TerminalFromSnapshot {
            outcome: "completed".into()
        }
    );
    terminal.content_truncated = true;
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&terminal),
            &[],
        ),
        ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-truncated"
        }
    );
    let mut stale = snapshot();
    stale.last_sequence = Some(2);
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&stale),
            &[],
        ),
        ReconcileDecision::StaleSnapshot
    );
    let mut active_gap = snapshot();
    active_gap.last_sequence = Some(5);
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&active_gap),
            &[],
        ),
        ReconcileDecision::Gap {
            reason: "missed-source-events"
        }
    );
}

#[test]
fn reconnect_checks_epoch_receipts_conflict_and_revocation() {
    assert_eq!(
        reconcile_reconnect(
            false,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&snapshot()),
            &[],
        ),
        ReconcileDecision::Forbidden
    );
    let mut wrong = cursor();
    wrong.epoch = 4;
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &wrong,
            Some(&snapshot()),
            &[],
        ),
        ReconcileDecision::WrongEpoch
    );
    let receipt = ReceiptObservation {
        epoch: 5,
        operation_id: "op-1".into(),
        state: ReceiptObservationState::Interrupted,
    };
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&snapshot()),
            &[receipt],
        ),
        ReconcileDecision::RequiresReconciliation {
            operation_id: "op-1".into(),
            state: ReceiptObservationState::Interrupted
        }
    );
    let mut terminal = cursor();
    terminal.terminal_outcome = Some("completed".into());
    terminal.terminal_source_sequence = Some(4);
    let mut final_snapshot = snapshot();
    final_snapshot.lifecycle = "finalized";
    final_snapshot.outcome = Some("completed".into());
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &terminal,
            Some(&final_snapshot),
            &[],
        ),
        ReconcileDecision::AlreadyTerminal {
            outcome: "completed".into()
        }
    );
    final_snapshot.outcome = Some("failed".into());
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &terminal,
            Some(&final_snapshot),
            &[],
        ),
        ReconcileDecision::Gap {
            reason: "terminal-conflict"
        }
    );
    final_snapshot.outcome = Some("completed".into());
    final_snapshot.last_sequence = Some(5);
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &terminal,
            Some(&final_snapshot),
            &[],
        ),
        ReconcileDecision::Gap {
            reason: "terminal-sequence-mismatch"
        }
    );
    terminal.terminal_source_sequence = None;
    final_snapshot.last_sequence = Some(4);
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &terminal,
            Some(&final_snapshot),
            &[],
        ),
        ReconcileDecision::Gap {
            reason: "terminal-sequence-missing"
        }
    );
    let initial = ObservationCursor::initial(5, "session-one", "run-one");
    let mut active_with_events = snapshot();
    active_with_events.last_sequence = Some(1);
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &initial,
            Some(&active_with_events),
            &[],
        ),
        ReconcileDecision::Gap {
            reason: "missed-source-events"
        }
    );
    let mut active_missing_sequence = snapshot();
    active_missing_sequence.last_sequence = None;
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&active_missing_sequence),
            &[],
        ),
        ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-sequence-missing"
        }
    );
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &ObservationCursor::initial(5, "session-one", "run-one"),
            Some(&active_missing_sequence),
            &[],
        ),
        ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-sequence-missing"
        }
    );
    let mut finalized_missing_sequence = final_snapshot;
    finalized_missing_sequence.last_sequence = None;
    assert_eq!(
        reconcile_reconnect(
            true,
            5,
            "session-one",
            "run-one",
            &cursor(),
            Some(&finalized_missing_sequence),
            &[],
        ),
        ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-sequence-missing"
        }
    );
}

#[test]
fn byte_bound_cancel_with_pending_queue_and_default_limits_are_bounded() {
    let mut byte_hub =
        ProjectionHub::with_limits(Projection::new(1, "session-one", "run-one"), 1, 64, 1);
    let subscriber = byte_hub.subscribe().unwrap();
    assert!(matches!(
        byte_hub.publish(1, &started(0)),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    assert_eq!(
        byte_hub.poll(subscriber),
        PollOutcome::Gap(LossReason::Overflow)
    );

    let mut cancel_hub = ProjectionHub::new(1, "session-one", "run-one");
    let subscriber = cancel_hub.subscribe().unwrap();
    assert!(matches!(
        cancel_hub.publish(1, &started(0)),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    cancel_hub.cancel_all();
    assert_eq!(
        cancel_hub.poll(subscriber),
        PollOutcome::Gap(LossReason::Cancelled)
    );

    let mut defaults = ProjectionHub::new(1, "session-one", "run-one");
    for _ in 0..MAX_SUBSCRIBERS {
        defaults.subscribe().unwrap();
    }
    assert_eq!(defaults.subscribe(), Err(LossReason::Overflow));
    let mut default_queue = ProjectionHub::new(1, "session-one", "run-one");
    let subscriber = default_queue.subscribe().unwrap();
    for sequence in 0..=MAX_SUBSCRIBER_EVENTS as u64 {
        assert!(matches!(
            default_queue.publish(1, &usage(sequence)),
            Ok(ProjectionOutcome::Emitted(_))
        ));
    }
    assert_eq!(
        default_queue.poll(subscriber),
        PollOutcome::Gap(LossReason::Overflow)
    );
}

#[test]
fn duplicate_fingerprint_covers_full_typed_event_beyond_wire_projection() {
    let child = nxa_core::provider::ChildCompletion::new(
        RunId::new("run-one").unwrap(),
        RequestId::new("job-one").unwrap(),
        nxa_core::provider::ChildStatus::Completed,
        "result".into(),
        false,
    )
    .unwrap();
    let first = run_event(0, EventPayload::ChildDelivered(child.clone()));
    let second = run_event(0, EventPayload::ChildDelivered(child.into_follow_up()));
    let mut projection = Projection::new(1, "session-one", "run-one");
    assert_eq!(
        projection.project(1, &first).unwrap(),
        ProjectionOutcome::Filtered
    );
    assert_eq!(
        projection.project(1, &second),
        Err(ProjectionError::ConflictingDuplicate)
    );

    let error = |message| {
        nxa_core::AgentError::new(
            nxa_core::ErrorCategory::StorageFailure,
            message,
            nxa_core::RetryGuidance::DoNotRetry,
        )
        .unwrap()
    };
    let first = run_event(
        0,
        EventPayload::RunFinished(
            RunFinished::new(
                RunOutcome::Completed,
                nxa_core::PersistenceState::SaveFailed,
                Some(error("save failed one")),
            )
            .unwrap(),
        ),
    );
    let second = run_event(
        0,
        EventPayload::RunFinished(
            RunFinished::new(
                RunOutcome::Completed,
                nxa_core::PersistenceState::SaveFailed,
                Some(error("save failed two")),
            )
            .unwrap(),
        ),
    );
    let mut finalized = Projection::new(1, "session-one", "run-one");
    assert!(matches!(
        finalized.project(1, &first),
        Ok(ProjectionOutcome::Emitted(_))
    ));
    assert!(
        !format!("{:?}", finalized.seen).contains("save failed one"),
        "duplicate state retains only digests"
    );
    assert_eq!(
        finalized.project(1, &second),
        Err(ProjectionError::ConflictingDuplicate)
    );
}

#[test]
fn context_reduction_projects_bounds_without_summary_text() {
    let mut projection = Projection::new(1, "session-one", "run-one");
    let event = run_event(
        0,
        EventPayload::ContextReduced {
            method: ContextReductionMethod::Truncate,
            removed_items: 1,
            retained_items: 2,
            item_limit: 4,
            retained_bytes: 100,
            byte_limit: 200,
        },
    );
    let ProjectionOutcome::Emitted(projected) = projection.project(1, &event).unwrap() else {
        panic!("context reduction emits");
    };
    assert_eq!(projected.kind, "context.reduced");
    assert_eq!(projected.detail["method"], "truncate");
    assert_eq!(projected.detail["removed_items"], 1);
    assert!(projected.detail.get("summary").is_none());
}

#[test]
fn dropped_text_with_continuous_sequence_reconciles_against_snapshot_without_fabrication() {
    let mut projection = Projection::new(9, "session-one", "run-one");
    let mut last = None;
    for event in [
        started(0),
        text(1),
        usage(2),
        finished(3, RunOutcome::Completed),
    ] {
        if let ProjectionOutcome::Emitted(projected) = projection.project(9, &event).unwrap() {
            last = Some(projected);
        }
    }
    let last = last.expect("terminal projection");
    assert_eq!(last.cursor, 2, "filtered text does not create a cursor gap");
    assert_eq!(last.source_sequence, 3);
    let cursor = ObservationCursor {
        epoch: 9,
        session: "session-one".into(),
        run: "run-one".into(),
        next_cursor: 3,
        last_source_sequence: Some(3),
        terminal_outcome: Some("completed".into()),
        terminal_source_sequence: Some(3),
    };
    let snapshot = SnapshotObservation {
        epoch: 9,
        session: "session-one".into(),
        run: "run-one".into(),
        last_sequence: Some(3),
        lifecycle: "finalized",
        outcome: Some("completed".into()),
        content_truncated: false,
        pending_approvals: 0,
    };
    assert_eq!(
        reconcile_reconnect(
            true,
            9,
            "session-one",
            "run-one",
            &cursor,
            Some(&snapshot),
            &[],
        ),
        ReconcileDecision::AlreadyTerminal {
            outcome: "completed".into()
        }
    );
}
