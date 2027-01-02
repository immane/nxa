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
mod tests;
