//! Bounded scoped event projection and reconnect reconciliation.
//!
//! This is the transport-neutral E15-E17 building block for a later shared
//! fan-out endpoint. One reader projects runtime events to allowlisted
//! observations with contiguous per-run cursors; any number of bounded
//! subscribers receive copies without blocking the reader. No text,
//! reasoning, tool arguments or approval details enter a projection.

use std::collections::VecDeque;

use nxa_core::{EventPayload, RunEvent, RunOutcome};
use serde_json::{Value, json};

pub const MAX_SUBSCRIBERS: usize = 8;
pub const MAX_SUBSCRIBER_EVENTS: usize = 64;
pub const MAX_SUBSCRIBER_BYTES: usize = 64 * 1024;
const MAX_PROJECTED_BYTES: usize = 16 * 1024;
const MAX_RETAINED_DUPLICATES: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedEvent {
    pub epoch: u64,
    pub session: String,
    pub run: String,
    pub cursor: u64,
    pub source_sequence: u64,
    pub kind: &'static str,
    pub terminal: bool,
    pub detail: Value,
}

impl ProjectedEvent {
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "epoch": self.epoch,
            "session": self.session,
            "run": self.run,
            "cursor": self.cursor,
            "source_sequence": self.source_sequence,
            "kind": self.kind,
            "terminal": self.terminal,
            "detail": self.detail,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ProjectionBody {
    kind: &'static str,
    terminal: bool,
    detail: Value,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectionError {
    WrongEpoch,
    WrongTarget,
    AfterTerminal,
    ConflictingDuplicate,
    UnverifiableDuplicate,
    SourceGap,
    Limit,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectionOutcome {
    Filtered,
    Duplicate,
    Emitted(ProjectedEvent),
}

pub struct Projection {
    lifecycle: bool,
    epoch: u64,
    session: String,
    run: String,
    next_cursor: u64,
    terminal: bool,
    last_source: Option<u64>,
    seen: VecDeque<(u64, [u8; 32])>,
}

impl Projection {
    #[must_use]
    pub fn new(epoch: u64, session: &str, run: &str) -> Self {
        Self {
            lifecycle: false,
            epoch,
            session: session.to_owned(),
            run: run.to_owned(),
            next_cursor: 0,
            terminal: false,
            last_source: None,
            seen: VecDeque::new(),
        }
    }

    /// Add redacted transition facts only for explicitly selected independent
    /// streams. The original scoped stream keeps its closed event vocabulary.
    #[must_use]
    pub fn lifecycle(epoch: u64, session: &str, run: &str) -> Self {
        Self {
            lifecycle: true,
            ..Self::new(epoch, session, run)
        }
    }

    fn map_event(&self, event: &RunEvent) -> Result<Option<ProjectionBody>, ProjectionError> {
        let payload = event.payload();
        let mapped = match payload {
            EventPayload::RunStarted { request } => ProjectionBody {
                kind: "run.started",
                terminal: false,
                detail: json!({
                    "request": request.as_str(),
                }),
            },
            EventPayload::UsageUpdated(usage) => ProjectionBody {
                kind: "usage.updated",
                terminal: false,
                detail: json!({
                    "input": usage.input_tokens(),
                    "output": usage.output_tokens(),
                    "cache_read": usage.cache_read_input_tokens(),
                    "cache_write": usage.cache_write_input_tokens(),
                    "finality": match usage.finality() {
                        nxa_core::UsageFinality::Provisional => "provisional",
                        nxa_core::UsageFinality::Final => "final",
                    },
                }),
            },
            EventPayload::ContextReduced {
                method,
                removed_items,
                retained_items,
                item_limit,
                retained_bytes,
                byte_limit,
            } => ProjectionBody {
                kind: "context.reduced",
                terminal: false,
                detail: json!({
                    "method": method.as_str(),
                    "removed_items": removed_items,
                    "retained_items": retained_items,
                    "item_limit": item_limit,
                    "retained_bytes": retained_bytes,
                    "byte_limit": byte_limit,
                }),
            },
            EventPayload::ApprovalRequired(_) => ProjectionBody {
                kind: "approval.required",
                terminal: false,
                detail: json!({ "pending": true }),
            },
            EventPayload::RunFinished(finished) => ProjectionBody {
                kind: "run.finished",
                terminal: true,
                detail: json!({
                    "outcome": outcome_name(finished.outcome()),
                    "persistence": match finished.persistence() {
                        nxa_core::PersistenceState::Ephemeral => "ephemeral",
                        nxa_core::PersistenceState::Saved => "saved",
                        nxa_core::PersistenceState::SaveFailed => "save-failed",
                    },
                    "error": finished.error().map(|_| "run failed"),
                }),
            },
            _ if self.lifecycle => {
                let kind = match payload {
                    EventPayload::UserSteered { .. } => "run.steered",
                    EventPayload::ChildDelivered(_) => "task.delivered",
                    EventPayload::ModelRequestStarted { .. } => "model.started",
                    EventPayload::ModelRequestFinished { .. } => "model.finished",
                    EventPayload::ModelResponseDiscarded { .. } => "model.discarded",
                    EventPayload::ModelRequestRetrying { .. } => "model.retrying",
                    EventPayload::ToolStarted(_) => "tool.started",
                    EventPayload::ToolFinished(_) => "tool.finished",
                    _ => return Ok(None),
                };
                let detail = match payload {
                    EventPayload::ModelRequestStarted { turn, .. }
                    | EventPayload::ModelRequestFinished { turn, .. }
                    | EventPayload::ModelResponseDiscarded { turn, .. }
                    | EventPayload::ModelRequestRetrying { turn, .. } => {
                        json!({"turn": turn.as_str()})
                    }
                    _ => json!({}),
                };
                ProjectionBody {
                    kind,
                    terminal: false,
                    detail,
                }
            }
            _ => return Ok(None),
        };
        let bytes = serde_json::to_vec(&mapped.detail).map_err(|_| ProjectionError::Limit)?;
        if bytes.len() > MAX_PROJECTED_BYTES {
            return Err(ProjectionError::Limit);
        }
        Ok(Some(mapped))
    }

    /// Projects one runtime event. The caller must have authenticated and
    /// bound epoch/session/run before calling. Filtered events advance only
    /// source tracking and never create a gap in projection cursors.
    pub fn project(
        &mut self,
        epoch: u64,
        event: &RunEvent,
    ) -> Result<ProjectionOutcome, ProjectionError> {
        if epoch != self.epoch {
            return Err(ProjectionError::WrongEpoch);
        }
        if event.session().as_str() != self.session || event.run().as_str() != self.run {
            return Err(ProjectionError::WrongTarget);
        }
        let seq = event.seq();
        if self.last_source.is_none() && seq != 0 {
            return Err(ProjectionError::SourceGap);
        }
        let mapped = self.map_event(event)?;
        // Hash the complete typed event, not the lossy wire projection, so
        // conflicting duplicates whose difference is filtered out still fail
        // closed. Only the digest is retained; no raw sensitive text is kept.
        let fingerprint = crate::control::sha256(format!("{event:?}").as_bytes());
        if let Some((_, prior_fingerprint)) = self.seen.iter().find(|(seen, _)| *seen == seq) {
            return Ok(if prior_fingerprint == &fingerprint {
                ProjectionOutcome::Duplicate
            } else {
                return Err(ProjectionError::ConflictingDuplicate);
            });
        }
        if self.last_source.is_some_and(|last| seq <= last) {
            return Err(ProjectionError::UnverifiableDuplicate);
        }
        if let Some(last) = self.last_source
            && seq != last.saturating_add(1)
        {
            return Err(ProjectionError::SourceGap);
        }
        if self.terminal {
            return Err(ProjectionError::AfterTerminal);
        }
        self.last_source = Some(seq);
        self.seen.push_back((seq, fingerprint));
        while self.seen.len() > MAX_RETAINED_DUPLICATES {
            self.seen.pop_front();
        }
        let Some(mapped) = mapped else {
            return Ok(ProjectionOutcome::Filtered);
        };
        let projected = ProjectedEvent {
            epoch,
            session: self.session.clone(),
            run: self.run.clone(),
            cursor: self.next_cursor,
            source_sequence: seq,
            kind: mapped.kind,
            terminal: mapped.terminal,
            detail: mapped.detail,
        };
        let bytes = serde_json::to_vec(&projected.to_json()).map_err(|_| ProjectionError::Limit)?;
        if bytes.len() > MAX_PROJECTED_BYTES {
            return Err(ProjectionError::Limit);
        }
        self.next_cursor = self.next_cursor.saturating_add(1);
        self.terminal = projected.terminal;
        Ok(ProjectionOutcome::Emitted(projected))
    }
}

fn outcome_name(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Completed => "completed",
        RunOutcome::Failed => "failed",
        RunOutcome::Refused => "refused",
        RunOutcome::Cancelled => "cancelled",
        RunOutcome::LimitReached => "limit-reached",
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LossReason {
    Overflow,
    Cancelled,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PollOutcome {
    Next(ProjectedEvent),
    Empty,
    Gap(LossReason),
    Unknown,
}

struct Subscriber {
    id: u64,
    queue: VecDeque<(ProjectedEvent, usize)>,
    bytes: usize,
    loss: Option<LossReason>,
}

/// One-reader bounded fan-out. Publishing never waits for a subscriber:
/// overflow marks only that subscriber lost and invalidates its cursor.
pub struct ProjectionHub {
    projection: Projection,
    // Monotonic IDs keep this small, bounded list sorted for polling.
    subscribers: Vec<Subscriber>,
    next_id: u64,
    max_subscribers: usize,
    max_events: usize,
    max_bytes: usize,
    closed: bool,
}

impl ProjectionHub {
    #[must_use]
    pub fn new(epoch: u64, session: &str, run: &str) -> Self {
        Self::with_limits(
            Projection::new(epoch, session, run),
            MAX_SUBSCRIBERS,
            MAX_SUBSCRIBER_EVENTS,
            MAX_SUBSCRIBER_BYTES,
        )
    }

    #[must_use]
    pub fn with_limits(
        projection: Projection,
        max_subscribers: usize,
        max_events: usize,
        max_bytes: usize,
    ) -> Self {
        Self {
            projection,
            subscribers: Vec::new(),
            next_id: 1,
            max_subscribers: max_subscribers.max(1),
            max_events: max_events.max(1),
            max_bytes: max_bytes.max(1),
            closed: false,
        }
    }

    /// A terminal projection has no replay buffer. Late readers need a snapshot.
    pub fn subscribe(&mut self) -> Result<u64, LossReason> {
        if self.closed || self.projection.terminal {
            return Err(LossReason::Closed);
        }
        if self.subscribers.len() >= self.max_subscribers {
            return Err(LossReason::Overflow);
        }
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or(LossReason::Closed)?;
        self.subscribers.push(Subscriber {
            id,
            queue: VecDeque::new(),
            bytes: 0,
            loss: None,
        });
        Ok(id)
    }

    pub fn unsubscribe(&mut self, id: u64) {
        if let Ok(index) = self.subscribers.binary_search_by_key(&id, |s| s.id) {
            self.subscribers.remove(index);
        }
    }

    pub fn publish(
        &mut self,
        epoch: u64,
        event: &RunEvent,
    ) -> Result<ProjectionOutcome, ProjectionError> {
        if self.closed {
            return Err(ProjectionError::Closed);
        }
        let outcome = match self.projection.project(epoch, event) {
            Ok(outcome) => outcome,
            Err(error) => {
                // A foreign event cannot invalidate this run. After terminal
                // delivery is queued, preserve it even if the source misbehaves.
                if !self.projection.terminal
                    && !matches!(
                        error,
                        ProjectionError::WrongEpoch | ProjectionError::WrongTarget
                    )
                {
                    self.close(LossReason::Closed);
                }
                return Err(error);
            }
        };
        if let ProjectionOutcome::Emitted(projected) = &outcome {
            let bytes = serde_json::to_vec(&projected.to_json())
                .map_err(|_| ProjectionError::Limit)?
                .len();
            for subscriber in &mut self.subscribers {
                if subscriber.loss.is_some() {
                    continue;
                }
                let overflow = subscriber.queue.len() >= self.max_events
                    || subscriber.bytes.saturating_add(bytes) > self.max_bytes;
                if overflow {
                    subscriber.queue.clear();
                    subscriber.bytes = 0;
                    subscriber.loss = Some(LossReason::Overflow);
                } else {
                    subscriber.queue.push_back((projected.clone(), bytes));
                    subscriber.bytes = subscriber.bytes.saturating_add(bytes);
                }
            }
        }
        Ok(outcome)
    }

    pub fn poll(&mut self, id: u64) -> PollOutcome {
        let Ok(index) = self.subscribers.binary_search_by_key(&id, |s| s.id) else {
            return PollOutcome::Unknown;
        };
        let subscriber = &mut self.subscribers[index];
        if let Some(loss) = subscriber.loss {
            return PollOutcome::Gap(loss);
        }
        let Some((event, bytes)) = subscriber.queue.pop_front() else {
            return PollOutcome::Empty;
        };
        subscriber.bytes = subscriber.bytes.saturating_sub(bytes);
        PollOutcome::Next(event)
    }

    /// Cancels every subscriber without waiting for queued delivery.
    pub fn cancel_all(&mut self) {
        self.close(LossReason::Cancelled);
    }

    fn close(&mut self, reason: LossReason) {
        self.closed = true;
        for subscriber in &mut self.subscribers {
            subscriber.queue.clear();
            subscriber.bytes = 0;
            subscriber.loss = Some(reason);
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservationCursor {
    pub epoch: u64,
    pub session: String,
    pub run: String,
    pub next_cursor: u64,
    pub last_source_sequence: Option<u64>,
    pub terminal_outcome: Option<String>,
    pub terminal_source_sequence: Option<u64>,
}

impl ObservationCursor {
    #[must_use]
    pub fn initial(epoch: u64, session: &str, run: &str) -> Self {
        Self {
            epoch,
            session: session.to_owned(),
            run: run.to_owned(),
            next_cursor: 0,
            last_source_sequence: None,
            terminal_outcome: None,
            terminal_source_sequence: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotObservation {
    pub epoch: u64,
    pub session: String,
    pub run: String,
    pub last_sequence: Option<u64>,
    pub lifecycle: &'static str,
    pub outcome: Option<String>,
    pub content_truncated: bool,
    pub pending_approvals: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiptObservationState {
    Pending,
    Finished,
    Interrupted,
    Reconciled,
    Expired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceiptObservation {
    pub epoch: u64,
    pub operation_id: String,
    pub state: ReceiptObservationState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReconcileDecision {
    Continue {
        next_cursor: u64,
    },
    AlreadyTerminal {
        outcome: String,
    },
    TerminalFromSnapshot {
        outcome: String,
    },
    StaleSnapshot,
    AwaitSnapshot {
        reason: &'static str,
    },
    RequiresReconciliation {
        operation_id: String,
        state: ReceiptObservationState,
    },
    Gap {
        reason: &'static str,
    },
    Forbidden,
    WrongEpoch,
    WrongTarget,
}

/// Reconciles a reconnect using only authenticated cursor, bounded snapshot
/// and receipt observations. A snapshot-derived completion is explicitly
/// labeled; this never synthesizes a terminal event, advances a cursor,
/// resubmits work or returns data after revoked access.
#[must_use]
pub fn reconcile_reconnect(
    access_granted: bool,
    expected_epoch: u64,
    expected_session: &str,
    expected_run: &str,
    cursor: &ObservationCursor,
    snapshot: Option<&SnapshotObservation>,
    receipts: &[ReceiptObservation],
) -> ReconcileDecision {
    if !access_granted {
        return ReconcileDecision::Forbidden;
    }
    if cursor.epoch != expected_epoch {
        return ReconcileDecision::WrongEpoch;
    }
    if cursor.session != expected_session || cursor.run != expected_run {
        return ReconcileDecision::WrongTarget;
    }
    if receipts.len() > 32 {
        return ReconcileDecision::Gap {
            reason: "receipt-limit",
        };
    }
    for receipt in receipts {
        if receipt.epoch != expected_epoch {
            return ReconcileDecision::WrongEpoch;
        }
        if matches!(
            receipt.state,
            ReceiptObservationState::Pending | ReceiptObservationState::Interrupted
        ) {
            return ReconcileDecision::RequiresReconciliation {
                operation_id: receipt.operation_id.clone(),
                state: receipt.state,
            };
        }
    }
    let Some(snapshot) = snapshot else {
        return ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-required",
        };
    };
    if snapshot.epoch != expected_epoch {
        return ReconcileDecision::WrongEpoch;
    }
    if snapshot.session != expected_session || snapshot.run != expected_run {
        return ReconcileDecision::WrongTarget;
    }
    if snapshot.content_truncated {
        return ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-truncated",
        };
    }
    if let (Some(observed), Some(cursor_seq)) =
        (snapshot.last_sequence, cursor.last_source_sequence)
        && observed < cursor_seq
    {
        return ReconcileDecision::StaleSnapshot;
    }
    if snapshot.lifecycle == "active" {
        if cursor.terminal_outcome.is_some() || cursor.terminal_source_sequence.is_some() {
            return ReconcileDecision::Gap {
                reason: "terminal-against-active-snapshot",
            };
        }
        return match (snapshot.last_sequence, cursor.last_source_sequence) {
            (Some(observed), Some(cursor_seq)) if observed > cursor_seq => ReconcileDecision::Gap {
                reason: "missed-source-events",
            },
            (Some(_), None) => ReconcileDecision::Gap {
                reason: "missed-source-events",
            },
            (None, _) => ReconcileDecision::AwaitSnapshot {
                reason: "snapshot-sequence-missing",
            },
            (Some(_), Some(_)) => ReconcileDecision::Continue {
                next_cursor: cursor.next_cursor,
            },
        };
    }
    if snapshot.lifecycle != "finalized" {
        return ReconcileDecision::Gap {
            reason: "unknown-lifecycle",
        };
    }
    let Some(snapshot_sequence) = snapshot.last_sequence else {
        return ReconcileDecision::AwaitSnapshot {
            reason: "snapshot-sequence-missing",
        };
    };
    let Some(outcome) = snapshot.outcome.clone() else {
        return ReconcileDecision::Gap {
            reason: "missing-outcome",
        };
    };
    if snapshot.pending_approvals != 0 {
        return ReconcileDecision::Gap {
            reason: "pending-after-terminal",
        };
    }
    if let Some(observed) = &cursor.terminal_outcome {
        let Some(terminal_sequence) = cursor.terminal_source_sequence else {
            return ReconcileDecision::Gap {
                reason: "terminal-sequence-missing",
            };
        };
        if terminal_sequence != snapshot_sequence {
            return ReconcileDecision::Gap {
                reason: "terminal-sequence-mismatch",
            };
        }
        return if observed == &outcome {
            ReconcileDecision::AlreadyTerminal {
                outcome: outcome.clone(),
            }
        } else {
            ReconcileDecision::Gap {
                reason: "terminal-conflict",
            }
        };
    }
    if cursor.terminal_source_sequence.is_some() {
        return ReconcileDecision::Gap {
            reason: "terminal-outcome-missing",
        };
    }
    ReconcileDecision::TerminalFromSnapshot { outcome }
}

#[cfg(test)]
mod tests {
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
            let ProjectionOutcome::Emitted(projected) = opted.project(epoch, &event).unwrap()
            else {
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
            "../../../extensions/protocol/fixtures/independent-v1.json"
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
        assert!(
            matches!(hub.poll(replacement), PollOutcome::Next(e) if e.terminal && e.cursor == 1)
        );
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
}
