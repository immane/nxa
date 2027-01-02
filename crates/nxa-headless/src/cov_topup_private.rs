use std::sync::Arc;
use std::time::Duration;

use nxa_core::{
    AgentError, ApprovalId, ApprovalNotice, AssistantText, CallId, EffectState, ErrorCategory,
    EventPayload, Evidence, ExecutionStatus, Limits, PersistenceState, RequestId, RetryGuidance,
    RunEvent, RunFinished, RunId, RunOutcome, SessionId, ToolFinishedInfo, ToolOutcome,
    ToolProgress, ToolStartedInfo, TurnId, Usage, UsageFinality,
};
use nxa_fakes::FakeProvider;
use nxa_runtime::EventStreams;
use tokio::sync::mpsc;

use super::{
    MAX_MANDATORY_EVENTS, MAX_REPORT_BYTES, Retention, RunConsumer, block_on_with_shutdown,
    build_runtime, consume_until_terminal, m0_tools, reconcile, request_cancel,
};
use crate::observation::{effect_name, evidence_name, execution_name, format_event};

/// Bounded wait used for every helper future: long enough that a
/// deterministic channel hand-off always wins, short enough that a
/// genuinely stuck helper fails the test instead of hanging it.
const HELPER_BUDGET: Duration = Duration::from_secs(1);
const HELPER_SHUTDOWN: Duration = Duration::from_millis(50);

fn session() -> SessionId {
    SessionId::new("sess-headless-1").expect("valid session")
}

fn run() -> RunId {
    RunId::new("run-1").expect("valid run")
}

fn event(seq: u64, payload: EventPayload) -> RunEvent {
    RunEvent::new(session(), run(), seq, payload)
}

fn text_event(seq: u64, body: &str) -> RunEvent {
    let fragment = AssistantText::new(TurnId::new("t1-0").expect("valid turn"), "item-1", body)
        .expect("bounded fragment");
    event(seq, EventPayload::AssistantTextDelta(fragment))
}

fn tool_started_event(seq: u64) -> RunEvent {
    event(
        seq,
        EventPayload::ToolStarted(ToolStartedInfo {
            call: CallId::new("c1-0").expect("valid call"),
            tool: nxa_core::ToolId::new("host_read", nxa_core::M0_REVISION).unwrap(),
            args_preview: None,
        }),
    )
}

fn approval_event(seq: u64) -> RunEvent {
    let notice = ApprovalNotice::new(
        ApprovalId::new("a1-0").expect("valid approval"),
        CallId::new("c1-0").expect("valid call"),
        "write dst",
        "m0-test-grant",
        Duration::from_secs(120),
    )
    .expect("notice builds")
    .with_args_preview(r#"{"path":"dst"}"#)
    .expect("bounded preview builds");
    event(seq, EventPayload::ApprovalRequired(notice))
}

fn terminal_event(seq: u64) -> RunEvent {
    event(
        seq,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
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
    event(
        seq,
        EventPayload::ToolFinished(ToolFinishedInfo {
            call: CallId::new("c1-0").expect("valid call"),
            outcome,
        }),
    )
}

/// One channel half preloaded with `events`. The sender is returned so a
/// test decides explicitly whether the channel stays open or closes.
fn half(events: Vec<RunEvent>) -> (mpsc::Receiver<RunEvent>, mpsc::Sender<RunEvent>) {
    let (sender, receiver) = mpsc::channel(events.len() + 1);
    for event in events {
        sender.try_send(event).expect("preloaded event fits");
    }
    (receiver, sender)
}

/// Two open halves with nothing queued: every `recv` stays pending, so a
/// helper under test can only finish through its own logic or its budget.
fn idle_streams() -> (EventStreams, mpsc::Sender<RunEvent>, mpsc::Sender<RunEvent>) {
    let (data, data_sender) = half(Vec::new());
    let (control, control_sender) = half(Vec::new());
    (EventStreams { data, control }, data_sender, control_sender)
}

fn fresh_runtime() -> nxa_runtime::Runtime {
    let (runtime, _streams) = build_runtime(
        Limits::m0_test(),
        Arc::new(FakeProvider::new(Vec::new())),
        m0_tools(),
    )
    .expect("the M0 composition registers cleanly");
    runtime
}

#[test]
fn ordering_saturation_refuses_success_even_after_a_completed_terminal() {
    let mut consumer = RunConsumer::new();
    consumer.ordering = nxa_runtime::transport::OrderedEventConsumer::new(2);
    consumer.ordering.adopt(&run());
    consumer.observe(tool_started_event(1));
    consumer.observe(tool_finished_event(2, 0));
    consumer.observe(approval_event(3));
    assert!(consumer.transport_over_limit);
    assert_eq!(consumer.ordering.pending_len(), 2);
    assert_eq!(consumer.ordering.gaps(), 0);

    consumer.observe(text_event(0, "late predecessor"));
    consumer.observe(terminal_event(4));
    consumer.flush_ordered();
    assert!(consumer.ordering.is_finalized());
    assert!(!consumer.retention.over_limit);
    assert!(matches!(
        consumer.ensure_report_complete(),
        Err(super::HeadlessError::Operation(message))
            if message.contains("ordering buffer saturated")
    ));
}

#[test]
fn an_approval_record_is_counted_and_retained_as_mandatory() {
    // The composition root installs no approval handler, so no public run
    // ever emits this record; the counter arm and the mandatory
    // classification are pinned directly instead.
    let mut consumer = RunConsumer::new();
    consumer.observe(approval_event(1));
    consumer.observe(tool_started_event(2));

    assert_eq!(
        consumer.approval_required, 1,
        "an approval record is counted once"
    );
    assert_eq!(consumer.tool_started, 1);
    assert_eq!(consumer.tool_finished, 0);
    assert_eq!(consumer.denied_calls, 0);
    assert_eq!(
        consumer.retention.mandatory.len(),
        2,
        "approvals are mandatory control content"
    );
    assert!(
        consumer.retention.presentation.is_empty(),
        "no presentation record was observed"
    );
    assert!(!consumer.retention.over_limit && !consumer.retention.truncated);
    assert!(
        consumer
            .retention
            .mandatory
            .iter()
            .any(|record| record.line.contains("kind=approval-required"))
    );
}

#[test]
fn run_consumer_orders_both_channels_and_flushes_a_terminal_gap() {
    let mut consumer = RunConsumer::new();
    consumer.ordering.adopt(&run());
    consumer.observe(terminal_event(2));
    consumer.observe(text_event(1, "before terminal"));
    consumer.observe(text_event(0, "start"));
    consumer.flush_ordered();

    let mut records: Vec<_> = consumer
        .retention
        .mandatory
        .iter()
        .chain(consumer.retention.presentation.iter())
        .collect();
    records.sort_by_key(|record| record.seq);
    assert_eq!(
        records.iter().map(|record| record.seq).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(consumer.ordering.gaps(), 0);
    assert!(consumer.ordering.is_finalized());
}

#[test]
fn retention_refuses_to_format_anything_once_the_mandatory_reserve_is_exceeded() {
    let mut retention = Retention::new();
    for seq in 0..=(MAX_MANDATORY_EVENTS as u64) {
        retention.retain(terminal_event(seq));
    }
    assert!(
        retention.over_limit,
        "the explicit refusal, never a dropped mandatory record"
    );
    assert_eq!(retention.mandatory.len(), MAX_MANDATORY_EVENTS);
    let bytes = retention.mandatory_bytes;

    // Past the refusal every later record is ignored entirely: neither the
    // presentation budget nor the truncation flag moves.
    retention.retain(text_event(9_000, "ignored"));
    retention.retain(terminal_event(9_001));
    assert_eq!(retention.mandatory.len(), MAX_MANDATORY_EVENTS);
    assert_eq!(retention.mandatory_bytes, bytes);
    assert!(retention.presentation.is_empty());
    assert!(
        !retention.truncated,
        "a refused report is an error value, not a truncated success"
    );
}

#[test]
fn eviction_stops_when_no_presentation_record_is_left_to_drop() {
    // Mandatory records alone outgrow the report budget. Eviction has
    // nothing left to pop, so it stops instead of looping or evicting a
    // mandatory record, and the mandatory reserve is still respected.
    let mut retention = Retention::new();
    for seq in 0..5 {
        retention.retain(tool_finished_event(seq, 65_000));
    }
    assert!(
        retention.presentation_bytes + retention.mandatory_bytes > MAX_REPORT_BYTES,
        "mandatory bytes alone exceed the report budget"
    );
    assert_eq!(
        retention.mandatory.len(),
        5,
        "mandatory records are never evicted"
    );
    assert!(
        !retention.over_limit,
        "the mandatory reserve is a separate, larger budget"
    );
    assert!(retention.presentation.is_empty());
    assert!(
        !retention.truncated,
        "nothing presentation was dropped, so nothing is reported as dropped"
    );
}

#[test]
fn consume_returns_the_terminal_record_and_every_prior_control_record() {
    let (control, _control_sender) = half(vec![
        tool_started_event(1),
        approval_event(2),
        terminal_event(3),
    ]);
    let (data, _data_sender) = half(Vec::new());
    let mut streams = EventStreams { data, control };
    let mut consumer = RunConsumer::new();

    let finished = block_on_with_shutdown(
        consume_until_terminal(&mut streams, &mut consumer),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");
    let finished = finished.expect("a queued terminal record is returned");
    assert_eq!(finished.outcome(), RunOutcome::Completed);
    assert_eq!(consumer.tool_started, 1);
    assert_eq!(consumer.approval_required, 1);
    assert_eq!(
        consumer.retention.mandatory.len(),
        3,
        "every drained record was retained"
    );
    assert_eq!(
        consumer.retention.mandatory[2].line,
        "rev=m0-test-1 type=event seq=3 run=run-1 kind=run-finished outcome=completed persistence=ephemeral error=none error-correlation=none"
    );
}

#[test]
fn consume_reports_a_closed_control_channel_instead_of_waiting_forever() {
    // A closed control channel is the one honest "no terminal record"
    // answer; the helper must return rather than block on a channel that
    // can never produce anything again.
    let (data, _data_sender) = half(Vec::new());
    let (control, control_sender) = half(Vec::new());
    drop(control_sender);
    let mut streams = EventStreams { data, control };
    let mut consumer = RunConsumer::new();

    let finished = block_on_with_shutdown(
        consume_until_terminal(&mut streams, &mut consumer),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");
    assert!(
        finished.is_none(),
        "a closed control channel yields no terminal record"
    );
    assert_eq!(consumer.tool_finished, 0);
    assert!(consumer.retention.mandatory.is_empty());
}

#[test]
fn reconcile_answers_true_on_a_terminal_record_and_false_on_an_expired_budget() {
    // Terminal record present: the helper stops on it and reports success.
    let (control, _control_sender) = half(vec![terminal_event(7)]);
    let (data, _data_sender) = half(Vec::new());
    let mut streams = EventStreams { data, control };
    let mut consumer = RunConsumer::new();
    let reconciled = block_on_with_shutdown(
        reconcile(&mut streams, &mut consumer, HELPER_BUDGET),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");
    assert!(reconciled, "a terminal record was observed");
    assert_eq!(consumer.retention.mandatory.len(), 1);

    // No terminal record and no channel activity: the helper gives up at
    // its own budget instead of waiting indefinitely.
    let (mut streams, _data_sender, _control_sender) = idle_streams();
    let mut consumer = RunConsumer::new();
    let reconciled = block_on_with_shutdown(
        reconcile(&mut streams, &mut consumer, Duration::from_millis(10)),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");
    assert!(!reconciled, "an expired budget is not a terminal record");
    assert!(consumer.retention.mandatory.is_empty());
}

#[test]
fn reconcile_drains_both_channels_and_survives_a_closed_half() {
    // Traffic on both channels is drained even when no terminal record ever
    // arrives: the presentation record and the non-terminal control record
    // are both observed and counted before the budget ends the wait.
    let (data, _data_sender) = half(vec![text_event(1, "late text")]);
    let (control, _control_sender) = half(vec![tool_started_event(2)]);
    let mut streams = EventStreams { data, control };
    let mut consumer = RunConsumer::new();
    consumer.ordering.adopt_from(&run(), 1);
    let reconciled = block_on_with_shutdown(
        reconcile(&mut streams, &mut consumer, Duration::from_millis(50)),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");
    assert!(!reconciled, "no terminal record arrived before the budget");
    assert_eq!(consumer.tool_started, 1);
    assert_eq!(
        consumer.retention.presentation.len(),
        1,
        "the presentation record was drained"
    );

    // A closed control channel ends reconciliation instead of parking on
    // it, and a closed data channel is simply skipped on every pass.
    let (data, data_sender) = half(Vec::new());
    drop(data_sender);
    let (control, control_sender) = half(Vec::new());
    drop(control_sender);
    let mut streams = EventStreams { data, control };
    let mut consumer = RunConsumer::new();
    let reconciled = block_on_with_shutdown(
        reconcile(&mut streams, &mut consumer, HELPER_BUDGET),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");
    assert!(
        reconciled,
        "a closed control channel ends the drain without an error"
    );
    assert!(consumer.retention.mandatory.is_empty());
}

#[test]
fn cancel_is_requested_for_an_unknown_run_without_panicking_or_waiting() {
    // The caller is already on an error path, so the reply is ignored, but
    // the request is still issued. An unknown run id answers
    // `StaleOrUnknownTarget`; the helper must return normally either way.
    let runtime = fresh_runtime();
    let unknown = RunId::new("run-never-submitted").expect("valid run id");
    let started = std::time::Instant::now();
    block_on_with_shutdown(
        request_cancel(&runtime, &unknown, HELPER_BUDGET),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cancellation never waits indefinitely"
    );

    // A second request is equally bounded: cancellation is idempotent from
    // the caller's point of view, whether or not it changes the reply.
    block_on_with_shutdown(
        request_cancel(&runtime, &unknown, HELPER_BUDGET),
        HELPER_SHUTDOWN,
    )
    .expect("the helper future completes");

    // The request identity is fixed and valid by construction, which is why
    // the static id is not a source of runtime failures.
    assert!(RequestId::new("req-headless-cancel").is_ok());
}

#[test]
fn preview_and_progress_records_encode_their_bounded_fields() {
    // No registered fake provider emits call-preview deltas or tool
    // progress, so neither record can appear in a public report.
    let preview = format_event(&event(
        1,
        EventPayload::ToolCallPreview {
            item_key: "item-1".to_owned(),
        },
    ));
    assert_eq!(
        preview,
        "rev=m0-test-1 type=event seq=1 run=run-1 kind=preview item=item-1"
    );

    let progress = ToolProgress::new(
        CallId::new("c1-0").expect("valid call"),
        "half a result",
        true,
    )
    .expect("bounded progress builds");
    let output = format_event(&event(2, EventPayload::ToolOutput(progress)));
    assert_eq!(
        output,
        "rev=m0-test-1 type=event seq=2 run=run-1 kind=tool-output call=c1-0 truncated=true preview-len=13"
    );
    // The raw preview text is never emitted, only its decoded length.
    assert!(!output.contains("half"));
}

#[test]
fn discarded_response_records_output_limit_cause_and_retry_plan() {
    let turn = TurnId::new("t1-0").expect("valid turn");
    let generic = format_event(&event(
        1,
        EventPayload::ModelResponseDiscarded {
            turn: turn.clone(),
            output_limit: None,
            retry: false,
        },
    ));
    assert_eq!(
        generic,
        "rev=m0-test-1 type=event seq=1 run=run-1 kind=model-response-discarded turn=t1-0"
    );
    for (cause, name) in [
        (nxa_core::OutputLimitNotice::Reasoning, "reasoning"),
        (nxa_core::OutputLimitNotice::Text, "text"),
        (nxa_core::OutputLimitNotice::Tool, "tool"),
        (nxa_core::OutputLimitNotice::OversizedEdit, "oversized_edit"),
        (nxa_core::OutputLimitNotice::Empty, "empty"),
    ] {
        let line = format_event(&event(
            2,
            EventPayload::ModelResponseDiscarded {
                turn: turn.clone(),
                output_limit: Some(cause),
                retry: true,
            },
        ));
        assert_eq!(
            line,
            format!(
                "rev=m0-test-1 type=event seq=2 run=run-1 kind=model-response-discarded turn=t1-0 output-limit={name} retry=true"
            )
        );
    }
    let stopped = format_event(&event(
        3,
        EventPayload::ModelResponseDiscarded {
            turn,
            output_limit: Some(nxa_core::OutputLimitNotice::Empty),
            retry: false,
        },
    ));
    assert!(
        stopped.ends_with("output-limit=empty retry=false"),
        "{stopped}"
    );
}

#[test]
fn every_usage_record_distinguishes_provisional_from_final() {
    // The scripted provider only reports final usage; the provisional arm
    // is pinned here so the two stay distinguishable on the wire.
    let provisional = format_event(&event(
        1,
        EventPayload::UsageUpdated(Usage::new(Some(12), Some(7), UsageFinality::Provisional)),
    ));
    assert_eq!(
        provisional,
        "rev=m0-test-1 type=event seq=1 run=run-1 kind=usage input=12 output=7 finality=provisional"
    );

    let final_usage = format_event(&event(
        2,
        EventPayload::UsageUpdated(Usage::new(None, None, UsageFinality::Final)),
    ));
    assert_eq!(
        final_usage,
        "rev=m0-test-1 type=event seq=2 run=run-1 kind=usage input=unknown output=unknown finality=final"
    );
}

#[test]
fn a_durable_terminal_record_reports_its_persistence_class() {
    // M0 storage is ephemeral, so `saved` and `save-failed` never appear
    // in a public report; both class names are pinned here instead.
    let saved = RunFinished::new(RunOutcome::Completed, PersistenceState::Saved, None)
        .expect("terminal record builds");
    let line = format_event(&event(1, EventPayload::RunFinished(saved)));
    assert!(
        line.ends_with("kind=run-finished outcome=completed persistence=saved error=none error-correlation=none"),
        "{line}"
    );

    let persistence_error = AgentError::new(
        ErrorCategory::StorageFailure,
        "session save failed",
        RetryGuidance::DoNotRetry,
    )
    .expect("static diagnostic builds");
    let save_failed = RunFinished::new(
        RunOutcome::Completed,
        PersistenceState::SaveFailed,
        Some(persistence_error),
    )
    .expect("terminal record builds");
    let line = format_event(&event(2, EventPayload::RunFinished(save_failed)));
    assert!(
        line.ends_with("persistence=save-failed error=none error-correlation=none"),
        "a persistence failure is not an execution failure: {line}"
    );
    assert!(
        !line.contains("session save failed"),
        "message text is never echoed: {line}"
    );
}

#[test]
fn the_outcome_class_tables_are_total_and_stable() {
    // No registered fake tool fails, times out, or is cancelled, so these
    // wire names are only reachable through the formatter itself.
    for (status, name) in [
        (ExecutionStatus::Succeeded, "succeeded"),
        (ExecutionStatus::Failed, "failed"),
        (ExecutionStatus::Denied, "denied"),
        (ExecutionStatus::Cancelled, "cancelled"),
        (ExecutionStatus::TimedOut, "timed-out"),
        (ExecutionStatus::Interrupted, "interrupted"),
    ] {
        assert_eq!(execution_name(status), name, "status {status:?}");
    }
    for (effect, name) in [
        (EffectState::NotStarted, "not-started"),
        (EffectState::KnownNotApplied, "known-not-applied"),
        (EffectState::KnownApplied, "known-applied"),
        (EffectState::Unknown, "unknown"),
    ] {
        assert_eq!(effect_name(effect), name, "effect {effect:?}");
    }
    for (evidence, name) in [
        (Evidence::HostObserved, "host-observed"),
        (Evidence::PluginReported, "plugin-reported"),
        (Evidence::Uncertain, "uncertain"),
    ] {
        assert_eq!(evidence_name(evidence), name, "evidence {evidence:?}");
    }
}

#[test]
fn an_unreached_tool_outcome_is_still_formatted_as_static_class_names() {
    // The same table, reached through the formatter: a failure with
    // honestly unknown effects is reported as static class names only.
    let outcome = ToolOutcome::new(
        ExecutionStatus::Failed,
        EffectState::Unknown,
        Evidence::Uncertain,
        "tool reported a failure",
        true,
    )
    .expect("bounded outcome builds");
    let line = format_event(&event(
        4,
        EventPayload::ToolFinished(ToolFinishedInfo {
            call: CallId::new("c1-0").expect("valid call"),
            outcome,
        }),
    ));
    assert!(
        line.ends_with("kind=tool-finished call=c1-0 status=failed effect=unknown evidence=uncertain truncated=true content-len=23 content=tool%20reported%20a%20failure"),
        "{line}"
    );
    // Interrupted, cancelled and timed-out share the same effect/evidence honesty: the
    // runtime cannot know whether the effect landed.
    for (status, name) in [
        (ExecutionStatus::Cancelled, "cancelled"),
        (ExecutionStatus::TimedOut, "timed-out"),
        (ExecutionStatus::Interrupted, "interrupted"),
    ] {
        let outcome = ToolOutcome::new(
            status,
            EffectState::Unknown,
            Evidence::Uncertain,
            "abandoned",
            false,
        )
        .expect("bounded outcome builds");
        let line = format_event(&event(
            5,
            EventPayload::ToolFinished(ToolFinishedInfo {
                call: CallId::new("c1-0").expect("valid call"),
                outcome,
            }),
        ));
        assert!(
            line.contains(&format!("status={name} effect=unknown evidence=uncertain")),
            "{line}"
        );
    }
}
