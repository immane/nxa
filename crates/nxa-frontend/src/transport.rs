//! Event transport: two bounded channels plus consume-side staleness checks.
//!
//! The data channel carries presentation traffic (text deltas, previews,
//! progress) and may coalesce adjacent text fragments for the same turn
//! item. The control channel carries approvals, outcomes, usage, and
//! terminal events, which are never coalesced and never silently dropped: a
//! full control channel ends the run with an explicit limit outcome. The
//! runtime assigns one shared contiguous per-run sequence after its own
//! batching. Capacities track the M0 lock table through [`Limits`].

use std::collections::BTreeMap;

use nxa_core::{EventPayload, Limits, RunEvent, RunId};
use tokio::sync::mpsc;

/// Bounded data-channel capacity in events (lock section 1).
pub const DATA_CAPACITY: usize = Limits::M0_TEST_EVENT_DATA_CAPACITY;
/// Bounded control-channel capacity in events (lock section 1).
pub const CONTROL_CAPACITY: usize = Limits::M0_TEST_EVENT_CONTROL_CAPACITY;
/// Default event-count budget for convenience consumers. Saturation returns
/// the unaccepted event; it is not evidence that a predecessor was lost.
pub const ORDERED_EVENT_BUFFER_CAPACITY: usize = DATA_CAPACITY + CONTROL_CAPACITY + 256;

/// Receivers for the two authoritative event channels. The runtime is the
/// sole publisher; there is exactly one consumer in the M0 baseline.
pub struct EventStreams {
    /// Presentation traffic; adjacent same-item text may be coalesced.
    pub data: mpsc::Receiver<RunEvent>,
    /// Approvals, outcomes, terminal events; never coalesced or dropped.
    pub control: mpsc::Receiver<RunEvent>,
}

/// Returns true when `payload` travels on the control channel.
#[must_use]
pub fn is_control_payload(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::RunStarted { .. }
            | EventPayload::UserSteered { .. }
            | EventPayload::ChildDelivered(_)
            | EventPayload::ContextReduced { .. }
            | EventPayload::ApprovalRequired(_)
            | EventPayload::ToolStarted(_)
            | EventPayload::ToolFinished(_)
            | EventPayload::ModelRequestStarted { .. }
            | EventPayload::ModelRequestFinished { .. }
            | EventPayload::ModelResponseDiscarded { .. }
            | EventPayload::ModelRequestRetrying { .. }
            | EventPayload::UsageUpdated(_)
            | EventPayload::RunFinished(_)
    )
}

/// Consume-path staleness check: frontends must reject updates whose owning
/// run is not the live one instead of applying them to the current run.
#[must_use]
pub fn event_is_live(event: &RunEvent, active_run: Option<&RunId>) -> bool {
    match active_run {
        Some(run) => event.run() == run,
        None => false,
    }
}

/// Bounded cross-channel sequence consumer shared by frontends.
///
/// It rejects foreign, duplicate, stale, and post-terminal traffic; emits
/// contiguous events immediately; and advances over missing sequence numbers
/// only when the caller explicitly flushes (for example after draining both
/// input channels on terminal or closure). Saturation returns ownership to
/// the caller, without advancing over a missing sequence.
/// Rendering, retention, reconnect, and closure policy remain caller-owned.
#[derive(Debug)]
pub struct OrderedEventConsumer {
    active: Option<RunId>,
    expected: u64,
    buffered: BTreeMap<u64, RunEvent>,
    capacity: usize,
    terminal_seq: Option<u64>,
    finalized: bool,
    gaps: u64,
    rejected: u64,
}

impl OrderedEventConsumer {
    /// Creates a consumer with a finite reorder budget and one additional
    /// slot reserved for its next contiguous predecessor.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            active: None,
            expected: 0,
            buffered: BTreeMap::new(),
            capacity: capacity.max(1),
            terminal_seq: None,
            finalized: false,
            gaps: 0,
            rejected: 0,
        }
    }

    /// Starts consuming one accepted run; previous buffered state is retired.
    pub fn adopt(&mut self, run: &RunId) {
        self.adopt_from(run, 0);
    }

    /// Starts consuming from a known first available sequence, used when a
    /// reconnect intentionally does not replay earlier stream records.
    pub fn adopt_from(&mut self, run: &RunId, first_sequence: u64) {
        self.active = Some(run.clone());
        self.expected = first_sequence;
        self.buffered.clear();
        self.terminal_seq = None;
        self.finalized = false;
    }

    /// Returns the currently adopted run, if any.
    #[must_use]
    pub fn active_run(&self) -> Option<&RunId> {
        self.active.as_ref()
    }

    /// Whether this run's terminal event has been emitted.
    #[must_use]
    pub fn is_finalized(&self) -> bool {
        self.finalized
    }

    /// Whether a terminal has arrived but is waiting for a sequence gap.
    #[must_use]
    pub fn has_terminal(&self) -> bool {
        self.terminal_seq.is_some() && !self.finalized
    }

    /// Whether out-of-order events are currently buffered.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.buffered.is_empty()
    }

    /// Number of currently buffered out-of-order events.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.buffered.len()
    }

    /// Number of missing sequence values explicitly skipped.
    #[must_use]
    pub fn gaps(&self) -> u64 {
        self.gaps
    }

    /// Number of rejected events.
    #[must_use]
    pub fn rejected(&self) -> u64 {
        self.rejected
    }

    /// Retains an event without advancing delivery. On saturation the caller
    /// retains ownership and must stop receiving or report a transport error.
    /// One extra slot is reserved for the missing predecessor.
    pub fn enqueue(&mut self, event: RunEvent) -> Result<(), Box<RunEvent>> {
        if self.finalized || self.active.as_ref() != Some(event.run()) {
            self.rejected = self.rejected.saturating_add(1);
            return Ok(());
        }
        let seq = event.seq();
        if seq < self.expected || self.terminal_seq.is_some_and(|terminal| seq > terminal) {
            self.rejected = self.rejected.saturating_add(1);
            return Ok(());
        }
        if self.buffered.contains_key(&seq) {
            self.rejected = self.rejected.saturating_add(1);
            return Ok(());
        }
        if self.buffered.len() >= self.capacity && seq != self.expected {
            return Err(Box::new(event));
        }
        if event.is_terminal() {
            if self.terminal_seq.is_some_and(|terminal| terminal != seq) {
                self.rejected = self.rejected.saturating_add(1);
                return Ok(());
            }
            self.terminal_seq = Some(seq);
            let after_terminal: Vec<u64> = self
                .buffered
                .range((seq.saturating_add(1))..)
                .map(|(buffered_seq, _)| *buffered_seq)
                .collect();
            for buffered_seq in after_terminal {
                self.buffered.remove(&buffered_seq);
                self.rejected = self.rejected.saturating_add(1);
            }
        }
        self.buffered.insert(seq, event);
        Ok(())
    }

    /// The next contiguous event, retained until acknowledged by `pop_ready`.
    pub fn peek_ready(&self) -> Option<&RunEvent> {
        self.buffered.get(&self.expected)
    }

    /// Lowest retained event, used to select the other FIFO channel when a
    /// bounded consumer must wait for a predecessor instead of reading ahead.
    pub fn first_pending(&self) -> Option<&RunEvent> {
        self.buffered.first_key_value().map(|(_, event)| event)
    }

    /// Next contiguous sequence required before delivery may advance.
    pub fn expected_sequence(&self) -> u64 {
        self.expected
    }

    /// Acknowledges delivery of exactly one contiguous event.
    pub fn pop_ready(&mut self) -> Option<RunEvent> {
        let event = self.buffered.remove(&self.expected)?;
        self.mark_emitted(&event);
        self.expected = self.expected.saturating_add(1);
        Some(event)
    }

    /// Adds an event and returns all newly deliverable events in sequence order.
    pub fn push(&mut self, event: RunEvent) -> Result<Vec<RunEvent>, Box<RunEvent>> {
        self.enqueue(event)?;
        Ok(self.take_ready())
    }

    /// Flushes buffered events in order and records any intervening gaps.
    pub fn flush(&mut self) -> Vec<RunEvent> {
        let mut ready = Vec::new();
        while let Some((&seq, _)) = self.buffered.iter().next() {
            if seq > self.expected {
                self.gaps = self.gaps.saturating_add(seq - self.expected);
                self.expected = seq;
            }
            let event = self.buffered.remove(&seq).expect("peeked key exists");
            self.mark_emitted(&event);
            ready.push(event);
            self.expected = self.expected.saturating_add(1);
            if self.finalized {
                self.rejected = self.rejected.saturating_add(self.buffered.len() as u64);
                self.buffered.clear();
                break;
            }
        }
        ready
    }

    fn take_ready(&mut self) -> Vec<RunEvent> {
        let mut ready = Vec::new();
        while let Some(event) = self.buffered.remove(&self.expected) {
            self.mark_emitted(&event);
            ready.push(event);
            self.expected = self.expected.saturating_add(1);
            if self.finalized {
                self.rejected = self.rejected.saturating_add(self.buffered.len() as u64);
                self.buffered.clear();
                break;
            }
        }
        ready
    }

    fn mark_emitted(&mut self, event: &RunEvent) {
        if event.is_terminal() {
            self.finalized = true;
            self.terminal_seq = Some(event.seq());
        }
    }
}
