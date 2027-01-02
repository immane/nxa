//! Single-active-run execution loop: lifecycle, policy, ordered events.
//!
//! M0 scope: one active run (a second `Submit` gets an explicit `Busy`
//! reply), declared-order sequential tool dispatch, and opt-in durable tool
//! operation records. Core ports stay synchronous; this crate adapts them
//! at its boundary with the blocking pool, never leaking async types into
//! `nxa-core`.
//!
//! Review-hardened invariants:
//! - no state guard is ever held across an `await` on the same mutex;
//! - provider/tool contexts carry the live [`CancellationToken`] and an
//!   absolute monotonic deadline (`with_control`);
//! - a timed-out worker stays owned by the runtime until it actually
//!   terminates; a quarantined worker blocks the next dispatch and a new run
//!   instead of racing an earlier operation;
//! - control delivery never silently drops a required event: a full channel
//!   buffers into a count/byte-bounded outbox with terminal reserve, and a
//!   closed consumer is classified separately from saturation;
//! - per-run sequence numbers commit only on a successful enqueue (or a
//!   committed outbox entry), so delivered sequences stay contiguous;
//! - every admitted candidate (including denials) consumes the per-run call
//!   budget; registration is fallible, descriptors are cached once, and
//!   schemas compile through `nxa-validation`;
//! - model context retains exact input, call, result, item-key, and provider
//!   references; reduction removes only whole completed exchanges.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant as StdInstant, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use nxa_context::CONTEXT_NOTICE_ITEM_KEY;
use nxa_context::{
    CONTEXT_NOTICE_TEXT, ContextBounds, TokenEstimator, context_calls_are_paired,
    history_exchange_effects_certain, is_context_notice, is_retained_evidence, memory_bytes,
    project_archived_outputs, project_bounded_history,
};
use nxa_core::commands::{EventSequence, MAX_TEXT_FRAGMENT_BYTES};
use nxa_core::tool::ToolAvailability;
use nxa_core::{
    AgentError, ApprovalBinding, ApprovalId, ApprovalNotice, ApproveCommand, ApprovedScope,
    AssistantText, BackendState, CallCandidate, CallId, CancelCommand, CancellationToken, Command,
    CommandReply, CommandResponse, ContinuationData, DenyCommand, EffectState, ErrorCategory,
    EventPayload, Evidence, ExecutionStatus, FinishReason, GetSnapshotCommand, ItemKey, Limits,
    ListSessionsCommand, ModelContextItem, ModelInstructions, ModelRequest, OutcomeSummary,
    OutputLimitNotice, PersistenceState, ProviderContext, ProviderEvent, ProviderPort, RequestId,
    RestoreSessionCommand, RetryGuidance, RunEvent, RunFinished, RunId, RunLifecycle, RunOutcome,
    STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionMetadata, SessionStore, Snapshot,
    SourceRecord, SubmitCommand, ToolAccess, ToolCall, ToolContext, ToolFinishedInfo, ToolId,
    ToolIntentRecord, ToolOutcome, ToolOutcomeRecord, ToolPort, ToolRegistration, ToolSpec,
    ToolStartedInfo, TurnId, Usage, UsageFinality,
};
use nxa_session::recover_session;
use nxa_validation::CompiledSchema;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{Mutex, Notify, OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinHandle;

use crate::policy::Policy;
use crate::transport::EventStreams;
mod admission;
mod approval;
mod cancellation;
mod construction;
mod driver;
mod execution;
mod exploration;
mod interaction;
mod model;
mod persistence;
mod quarantine;
mod recording;
mod session;
mod streaming;
mod terminal;
mod validation;
use model::*;
use session::*;
use streaming::*;
use terminal::*;
mod archive;
mod context_compaction;
mod contributions;
pub use contributions::{ContextFrame, ContextSource};
mod lifecycle;
#[cfg(test)]
use crate::transport::{CONTROL_CAPACITY, DATA_CAPACITY};
use context_compaction::PendingCompaction;
#[cfg(test)]
use context_compaction::prepare_context_request;
pub use lifecycle::{HookFuture, HookReport, HookReview, RunHook};
use nxa_core::hooks::HookPoint;

// Observation time for cooperative cleanup, not additional execution authority.
const TOOL_CLEANUP_GRACE: Duration = Duration::from_secs(2);
// Observe an already-started durable write after cancellation without granting
// new model/tool work or waiting indefinitely on a blocked filesystem.
// Recording writes that contain a decided tool outcome must not be abandoned on
// this short bound; they get REQUIRED_STORE_GRACE after cancellation instead.
const STORE_CLEANUP_GRACE: Duration = Duration::from_millis(250);
/// After cancellation, how long a write that records an already-decided tool
/// outcome or its source batch may still complete (never beyond the run
/// deadline). Long enough for a slow but healthy filesystem; a stuck worker is
/// still reported as interrupted instead of delaying the terminal indefinitely.
const REQUIRED_STORE_GRACE: Duration = Duration::from_secs(5);
// Recheck only revocable registrations while they have an outstanding approval.
const APPROVAL_REVOCATION_CHECK: Duration = Duration::from_millis(100);
/// How long an abandoned provider worker gets to observe the already-requested
/// cancellation before it is registered as an admission-blocking quarantine.
/// A worker that exits within this grace leaves admission open for the next
/// run; a worker that ignores cancellation stays owned and quarantined.
const PROVIDER_EXIT_GRACE: Duration = Duration::from_millis(500);

/// Single-run lifecycle states (design 02-execution baseline).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// No run is active.
    Idle,
    /// Submission accepted, context assembled within limits.
    Preparing,
    /// One model-turn invocation in flight.
    CallingModel,
    /// Complete turn accepted; candidates admitted in declared order.
    ValidatingTools,
    /// Confirmation-required call waiting for a grant decision.
    AwaitingApproval,
    /// An authorized admitted call is executing within its deadline.
    ExecutingTool,
    /// Actual outcome recorded; never fabricated after the fact.
    RecordingResult,
    /// Terminal event published exactly once.
    Finished,
}

/// Runtime configuration: effective budgets, policy, and whether an
/// explicit approval handler exists. Without a handler, headless
/// confirmation-required calls are denied, never auto-approved or hung.
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// Finite effective budgets; zero budgets are rejected at construction.
    pub limits: Limits,
    /// Auto-approve predicate plus the bound policy revision.
    pub policy: Policy,
    /// True when something consumes `ApprovalRequired` and answers.
    pub has_approval_handler: bool,
}

/// Cloneable handle over one single-run runtime.
#[derive(Clone)]
pub struct Runtime {
    shared: Arc<Shared>,
    provider_override: Option<Arc<dyn ProviderPort + Send + Sync>>,
    observer: Option<EventObserver>,
    decision_provider: Option<Arc<dyn DecisionProvider>>,
    hooks: Arc<[RunHook]>,
    hook_reports: Option<std::sync::mpsc::SyncSender<HookReport>>,
    task_hooks: Arc<[RunHook]>,
    context_source: Option<Arc<dyn ContextSource>>,
    constraints: Option<Arc<RunConstraints>>,
    authority: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

/// Immutable ceiling attached by the host at admission. It can only narrow
/// the runtime's validated registrations and policy.
#[derive(Clone)]
pub struct RunConstraints {
    pub read_only: bool,
    pub delegate: bool,
    pub tools: std::collections::BTreeSet<String>,
}

impl RunConstraints {
    fn permits(&self, name: &str) -> bool {
        self.tools.contains(name) && (self.delegate || !name.starts_with("delegate_"))
    }
}

type EventObserver = Arc<dyn Fn(&RunEvent) + Send + Sync>;

/// A trusted broker, never the peer itself. It must authorize both parties,
/// refuse human-only calls and disclose only the bounded decision projection.
/// Dropping a pending future cancels the request. `None` is a final denial.
pub trait DecisionProvider: Send + Sync {
    fn request(
        &self,
        session: &SessionId,
        binding: &ApprovalBinding,
        access: ToolAccess,
        deadline: StdInstant,
    ) -> DecisionFuture;

    /// Audited providers keep the permit live across required start delivery.
    /// A single-phase provider can only check before announcing a start.
    fn request_for_dispatch(
        &self,
        session: &SessionId,
        binding: &ApprovalBinding,
        access: ToolAccess,
        deadline: StdInstant,
    ) -> DecisionFuture<DispatchCheck> {
        let reply = self.request(session, binding, access, deadline);
        Box::pin(async move {
            let check = reply.await?;
            let check: DispatchCheck =
                Box::new(move || if check() { Some(Box::new(|| {})) } else { None });
            Some(check)
        })
    }
}

/// Recheck and consume once at the dispatch boundary, without I/O or reentry.
pub type DispatchPermit = Box<dyn FnOnce() -> bool + Send>;
/// Check the binding before announcing a start. Only consume the resulting
/// permit after delivery and the final authority checks. Dropping it denies.
pub type DispatchCheck = Box<dyn FnOnce() -> Option<DispatchCommit> + Send>;
pub type DispatchCommit = Box<dyn FnOnce() + Send>;
pub type DecisionFuture<T = DispatchPermit> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Option<T>> + Send>>;

/// Adapt a staged decision for callers that check and consume in one step.
pub fn immediate_decision(reply: DecisionFuture<DispatchCheck>) -> DecisionFuture {
    Box::pin(async move {
        let check = reply.await?;
        let permit: DispatchPermit = Box::new(move || {
            let Some(consume) = check() else {
                return false;
            };
            consume();
            true
        });
        Some(permit)
    })
}

/// Non-owning reference for host tools registered inside the same runtime.
pub struct WeakRuntime(std::sync::Weak<Shared>);

impl WeakRuntime {
    /// Returns the owning runtime if it is still live.
    pub fn upgrade(&self) -> Option<Runtime> {
        self.0.upgrade().map(|shared| Runtime {
            shared,
            provider_override: None,
            observer: None,
            decision_provider: None,
            hooks: Arc::default(),
            hook_reports: None,
            task_hooks: Arc::default(),
            context_source: None,
            constraints: None,
            authority: None,
        })
    }
}

pub use nxa_schedule::SteeringReceipt;

#[cfg(test)]
type DispatchSample = (RunId, CallId, StdInstant, StdInstant);

struct Shared {
    #[cfg(all(unix, feature = "session-tasks-internal"))]
    commands: std::sync::OnceLock<Option<Arc<nxa_schedule::command::Commands>>>,
    #[cfg(test)]
    dispatch_probe: StdMutex<Option<std::sync::mpsc::Sender<DispatchSample>>>,
    live_reasoning: AtomicBool,
    diagnostic_writer: StdMutex<Option<Box<dyn std::io::Write + Send>>>,
    instructions: ModelInstructions,
    limits: Limits,
    effective_output_budget: usize,
    context_items_bound: usize,
    policy: Policy,
    session_directories: StdMutex<HashMap<SessionId, Vec<std::path::PathBuf>>>,
    session_tool_grants: StdMutex<HashMap<SessionId, HashMap<ToolId, ApprovedScope>>>,
    has_approval_handler: bool,
    provider: Arc<dyn ProviderPort + Send + Sync>,
    tools: HashMap<String, RegisteredTool>,
    tool_definitions: Vec<ToolSpec>,
    helper_edit_schema: Option<(ToolSpec, CompiledSchema)>,
    session_store: Option<Arc<StdMutex<Box<dyn SessionStore + Send>>>>,
    /// A write unresolved after cleanup must be reconciled by reopening, never retried.
    store_uncertain: AtomicBool,
    state: Mutex<State>,
    data_tx: mpsc::Sender<RunEvent>,
    control_tx: mpsc::Sender<RunEvent>,
    /// Committed control events that could not enter the bounded channel.
    /// Explicit event and byte ceilings bound retained transport state.
    outbox: StdMutex<VecDeque<RunEvent>>,
    outbox_events: AtomicUsize,
    outbox_bytes: AtomicUsize,
    control_exhausted: AtomicBool,
    flushing: AtomicBool,
    control_closed: AtomicBool,
    incarnation: u64,
    run_counter: AtomicU64,
    terminal_changed: Notify,
    side_question_active: AtomicBool,
    exploration_workers: crate::delegation::ExplorationWorkers,
}

struct SideQuestionGuard(Arc<Shared>);

impl Drop for SideQuestionGuard {
    fn drop(&mut self) {
        self.0.side_question_active.store(false, Ordering::Release);
    }
}

struct SideQuestionCancel(CancellationToken);

impl Drop for SideQuestionCancel {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Cloneable owner for one session store shared by multiple runtime instances.
/// The store's own single-writer lock remains held until every clone drops.
#[derive(Clone)]
pub struct SessionStoreHandle(Arc<StdMutex<Box<dyn SessionStore + Send>>>);

impl SessionStoreHandle {
    pub fn indexed(&self) -> bool {
        self.0.lock().expect("session store lock").indexed()
    }

    pub fn project_handle(&self, project: Option<&str>) -> Result<Self, AgentError> {
        let store = self.0.lock().map_err(|_| {
            runtime_error(
                ErrorCategory::StorageFailure,
                "session store is unavailable",
            )
        })?;
        Ok(store
            .project_store(project)?
            .map_or_else(|| self.clone(), Self::new))
    }

    pub fn saved_identity(&self, id: &SessionId) -> Result<Option<(String, u64, u64)>, AgentError> {
        self.0
            .lock()
            .map_err(|_| {
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                )
            })?
            .saved_identity(id)
    }

    pub fn list_page(
        &self,
        cursor: Option<&nxa_core::store::SessionCursor>,
        limit: usize,
    ) -> Result<nxa_core::store::SessionPage, AgentError> {
        self.0
            .lock()
            .map_err(|_| {
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                )
            })?
            .list_page(cursor, limit)
    }

    /// Wraps an opened store so runtimes can share one serialized owner.
    #[must_use]
    pub fn new(store: Box<dyn SessionStore + Send>) -> Self {
        Self(Arc::new(StdMutex::new(store)))
    }

    /// Lists bounded saved-session metadata for a presentation layer.
    pub fn list_sessions(&self, limit: usize) -> Result<Vec<SessionMetadata>, AgentError> {
        self.0
            .lock()
            .map_err(|_| runtime_error(ErrorCategory::Internal, "session store is unavailable"))?
            .list_sessions(limit)
    }

    /// Lists visible history and reports degraded shared reads.
    pub fn session_listing(
        &self,
        limit: usize,
    ) -> Result<nxa_core::store::SessionListing, AgentError> {
        self.0
            .lock()
            .map_err(|_| runtime_error(ErrorCategory::Internal, "session store is unavailable"))?
            .session_listing(limit)
    }

    /// Loads one saved checkpoint without restoring it into a runtime.
    pub fn load_session(&self, session: &SessionId) -> Result<SessionCheckpoint, AgentError> {
        self.0
            .lock()
            .map_err(|_| runtime_error(ErrorCategory::Internal, "session store is unavailable"))?
            .load_session(session)
    }

    /// Reads bounded original source records for historical display.
    pub fn load_source_records(
        &self,
        session: &SessionId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<Vec<SourceRecord>, AgentError> {
        self.0
            .lock()
            .map_err(|_| runtime_error(ErrorCategory::Internal, "session store is unavailable"))?
            .load_source_records(session, after_sequence, limit)
    }

    /// Returns the newest stored source sequence for one session.
    pub fn last_source_sequence(&self, session: &SessionId) -> Result<u64, AgentError> {
        self.0
            .lock()
            .map_err(|_| runtime_error(ErrorCategory::Internal, "session store is unavailable"))?
            .last_source_sequence(session)
    }

    /// Deletes one explicitly selected persisted conversation.
    pub fn delete_session(&self, session: &SessionId) -> Result<(), AgentError> {
        self.0
            .lock()
            .map_err(|_| runtime_error(ErrorCategory::Internal, "session store is unavailable"))?
            .delete_session(session)
    }

    /// Host must hold the source session's admission guard until publication.
    /// The store lock serializes the revision comparison and fresh branch.
    pub fn fork_before(
        &self,
        source: &SessionId,
        destination: &SessionId,
        request: &nxa_session::rewind::RewindRequest,
    ) -> Result<nxa_session::rewind::EditablePrompt, AgentError> {
        let mut store = self.0.lock().map_err(|_| {
            runtime_error(
                ErrorCategory::StorageFailure,
                "session store is unavailable",
            )
        })?;
        store.prepare_restore(source)?;
        let result = nxa_session::rewind::fork_before(store.as_mut(), source, destination, request);
        store.finish_restore(source, false);
        result
    }
}

struct RegisteredTool {
    spec: ToolSpec,
    schema: CompiledSchema,
    port: Arc<dyn ToolPort + Send + Sync>,
    access: ToolAccess,
}

struct HelperEditLaunch<'a> {
    patch: ToolRegistration,
    authority: Arc<dyn nxa_permissions::EditAuthority>,
    admission: &'a ToolContext,
}

struct State {
    active: Option<ActiveRun>,
    restore_busy: bool,
    last: Option<FinishedRun>,
    /// Whole completed exchanges, globally bounded by the context budgets.
    history: VecDeque<RetainedExchange>,
    /// Sessions whose completed cache lost one or more exchanges and need a
    /// model-visible notice on their next accepted run.
    history_omissions: Vec<HistoryOmission>,
    /// Bounded fallback for overflowed per-session omission markers. Kept
    /// pending for the runtime lifetime so no session silently loses notice.
    history_omission_fallback_items: usize,
    /// Once uncertain evidence cannot be retained within the finite cache,
    /// refuse further model work rather than silently authorizing blind retries.
    history_safety_exhausted: bool,
    /// Sessions initialized or explicitly loaded through this runtime's store.
    durable_sessions: HashSet<SessionId>,
    /// Workers whose termination is not yet established. A non-empty list
    /// blocks new runs and further dispatch; each opaque entry is removed only
    /// when its own owner finishes.
    quarantine: Vec<QuarantineMeta>,
    next_quarantine_id: u64,
}

impl State {
    fn quarantine(&mut self, run: &RunId) -> u64 {
        let id = self.next_quarantine_id;
        self.next_quarantine_id = self.next_quarantine_id.wrapping_add(1);
        self.quarantine.push(QuarantineMeta {
            id,
            run: run.clone(),
        });
        id
    }

    fn release_quarantine(&mut self, id: u64) {
        self.quarantine.retain(|meta| meta.id != id);
    }
}

struct RetainedExchange {
    session: SessionId,
    items: Vec<ModelContextItem>,
    derived_memory: Option<String>,
}

struct HistoryOmission {
    session: SessionId,
    removed_items: usize,
}

struct QuarantineMeta {
    id: u64,
    run: RunId,
}

struct PendingApproval {
    binding: ApprovalBinding,
    run_tool: bool,
    directory: Option<std::path::PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApprovalDecision {
    Once,
    SessionDirectory,
    RunTool,
    SessionTool,
    Deny,
}

struct QueuedCall {
    call: ToolCall,
    item_key: String,
    provider_ref: String,
    needs_approval: bool,
    access: ToolAccess,
}

struct CurrentCall {
    call: ToolCall,
    item_key: String,
    provider_ref: String,
    binding: Option<ApprovalBinding>,
    dispatched: bool,
}

/// Provisional prefixes already published live while a streaming provider
/// turn is still in flight. The authoritative batch still carries the full
/// event list for validation and records; ingestion consults these keys to
/// publish each prefix exactly once instead of replaying it.
#[derive(Default)]
struct StreamedPrefix {
    request_cap: Option<u32>,
    /// Text already published per item, used to validate and append the
    /// authoritative batch suffix without replaying or hiding mismatches.
    text: HashMap<String, String>,
    reasoning: String,
    /// Preview item keys already announced as `ToolCallPreview`.
    preview_keys: HashSet<String>,
    retained_bytes: usize,
    identity_bytes: usize,
    event_count: usize,
    /// The adapter published retry progress for this invocation. Such an
    /// adapter already owns a bounded retry schedule, so a fresh-turn runtime
    /// recovery would multiply it instead of adding coverage.
    retry_reported: bool,
    usage_updates: usize,
    /// Only retain estimates that could be replayed in a bounded batch.
    usage_prefix: Vec<Usage>,
    usage_replayed: Vec<Usage>,
    exceeded: Option<&'static str>,
}

/// Provisional bridge has independent queue, payload, text-output, and event
/// ceilings; none of these substitutes for the authoritative batch budget.
const PROVISIONAL_STREAM_CAPACITY: usize = 64;
const PROVISIONAL_STREAM_BYTE_CAPACITY: usize = 1_048_576;
const PROVISIONAL_USAGE_UPDATE_LIMIT: usize = 16;
const CONTROL_OUTBOX_EVENT_LIMIT: usize = 256;
const CONTROL_OUTBOX_BYTE_LIMIT: usize = 1_048_576;
const CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES: usize = 65_536;
const MAX_HISTORY_OMISSION_SESSIONS: usize = 128;

struct ActiveRun {
    task_hooks: Arc<[RunHook]>,
    task_reports: Option<std::sync::mpsc::SyncSender<HookReport>>,
    model_hooks_present: bool,
    authority: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    constraints: Option<Arc<RunConstraints>>,
    observer: Option<EventObserver>,
    hook_budget: nxa_core::hooks::ContinuationBudget,
    hook_turns: u8,
    run_instructions: Option<ModelInstructions>,
    context_management: nxa_core::ContextManagementSettings,
    /// Frozen settings for a separately routed summary model. `None` follows
    /// the session model's `context_management` snapshot.
    summary_context_management: Option<nxa_core::ContextManagementSettings>,
    summary_max_output_tokens: Option<u32>,
    reasoning_replay_policy: nxa_core::ReasoningReplayPolicy,
    background_summary: Option<context_compaction::HeldSummary>,
    derived_memory: Option<String>,
    pending_compaction: Option<PendingCompaction>,
    input_estimate: u64,
    token_estimator: TokenEstimator,
    summary_token_estimator: TokenEstimator,
    instruction_bytes: usize,
    context_note: String,
    context_note_bytes: usize,
    phase: RunState,
    run: RunId,
    run_n: u64,
    session: SessionId,
    request: RequestId,
    profile: String,
    /// True when confirmation-required tools must be denied without
    /// prompting. Copied from [`SubmitCommand::read_only`]: the frontend
    /// sets it from the resolved agent mode and the runtime enforces it at
    /// tool dispatch, so a read-only run can never execute a write no
    /// matter which frontend submitted it.
    read_only: bool,
    allow_helper_edits: bool,
    child_follow_up: bool,
    command_follow_up: bool,
    started: StdInstant,
    deadline: StdInstant,
    token: CancellationToken,
    wake: Arc<Notify>,
    cancelled: bool,
    turn_seq: u64,
    call_seq: u64,
    approval_seq: u64,
    turns_used: u32,
    calls_used: u32,
    /// Fresh task requests may replace discarded responses, never resume them.
    output_limit_recovery_used: bool,
    pending_output_retry: Option<OutputLimitNotice>,
    response_recovery_note: Option<&'static str>,
    access_failure_attempts: usize,
    continuation: Option<ContinuationData>,
    conversation: Vec<ModelContextItem>,
    steering: VecDeque<(RequestId, ModelContextItem, SteeringReceipt)>,
    explorations: crate::delegation::Explorations,
    /// Index of the first context item not yet committed to source history.
    source_cursor: usize,
    history_len: usize,
    inherited_history: bool,
    initial_context_reduction: Option<ContextReduction>,
    pending_omission_items: usize,
    queue: VecDeque<QueuedCall>,
    current: Option<CurrentCall>,
    dispatched_calls: HashSet<CallId>,
    run_tool_grants: HashMap<ToolId, ApprovedScope>,
    pending: HashMap<ApprovalId, PendingApproval>,
    decided: HashMap<ApprovalId, bool>,
    outcomes: Vec<OutcomeSummary>,
    outcome_slot: Option<(CallId, ToolOutcome)>,
    next_seq: EventSequence,
    last_seq: Option<EventSequence>,
    pending_text: Option<AssistantText>,
    data_dropped: bool,
    /// Set once `u64::MAX` is committed: no further sequence exists, so
    /// every later emit is refused instead of reusing the final value
    /// (frontends reject duplicate sequences).
    sequence_exhausted: bool,
    last_usage: Option<Usage>,
    published_usage: Option<Usage>,
    force_terminal: Option<RunOutcome>,
    authority_withdrawn: bool,
    terminal: Option<RunOutcome>,
    terminal_error: Option<AgentError>,
    persistence_error: Option<AgentError>,
    session_size_warning: bool,
    delivery_closed: bool,
    finished_sent: bool,
}

impl ActiveRun {
    fn summary_context_management(&self) -> nxa_core::ContextManagementSettings {
        self.summary_context_management
            .unwrap_or(self.context_management)
    }
}

struct FinishedRun {
    run: RunId,
    session: SessionId,
    outcome: RunOutcome,
    last_seq: Option<EventSequence>,
    outcomes: Vec<OutcomeSummary>,
    truncated: bool,
    terminal_delivered: bool,
    explorations: crate::delegation::Explorations,
}

/// Terminal decision produced by one state-machine step.
struct Terminal {
    outcome: RunOutcome,
    error: Option<AgentError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ContextReduction {
    method: nxa_core::ContextReductionMethod,
    removed_items: usize,
    retained_items: usize,
    retained_bytes: usize,
}

impl Terminal {
    fn completed() -> Self {
        Self {
            outcome: RunOutcome::Completed,
            error: None,
        }
    }

    fn refused() -> Self {
        Self {
            outcome: RunOutcome::Refused,
            error: None,
        }
    }

    fn cancelled() -> Self {
        Self {
            outcome: RunOutcome::Cancelled,
            error: None,
        }
    }

    fn cancelled_with(error: AgentError) -> Self {
        Self {
            outcome: RunOutcome::Cancelled,
            error: Some(error),
        }
    }

    fn limit(message: &'static str) -> Self {
        Self {
            outcome: RunOutcome::LimitReached,
            error: Some(runtime_error(ErrorCategory::ResourceLimit, message)),
        }
    }

    fn failed(error: AgentError) -> Self {
        Self {
            outcome: RunOutcome::Failed,
            error: Some(error),
        }
    }

    fn failed_internal(message: &'static str) -> Self {
        Self::failed(runtime_error(ErrorCategory::Internal, message))
    }
}

/// Fresh-turn recoveries after the adapter's own bounded retry schedule.
/// Each recovery can itself re-run that schedule, so this stays small: a
/// persistent outage must surface as a terminal failure, not an hours-long
/// wait. Real adapters that retried internally also emit retry notices, which
/// already suppress this path; it remains for adapters without their own
/// bounded schedule. Failed access attempts still do not spend successful
/// model turns.
const MAX_PROVIDER_RECOVERY_ATTEMPTS: usize = 2;

/// Control-delivery classification: saturation is not a disconnect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlOutcome {
    Sent,
    Buffered,
    Closed,
    Exhausted,
}

/// How a caller waits for a blocking session-store write. Required recording
/// writes must not be abandoned merely because the run was cancelled; they get
/// a bounded post-cancellation grace, and the run deadline bounds both policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreWait {
    CancelAware,
    Required,
}

enum StoreWrite {
    Intent(ToolIntentRecord),
    Outcome(ToolOutcomeRecord),
    Input {
        profile: String,
        item: ModelContextItem,
        already_initialized: bool,
    },
    Sources(Vec<ModelContextItem>, StoreWait),
}

impl StoreWrite {
    fn commit(
        self,
        store: &mut dyn SessionStore,
        session: &SessionId,
        run: &RunId,
    ) -> Result<(), AgentError> {
        match self {
            Self::Intent(intent) => store.record_session_intent(session, &intent),
            Self::Outcome(outcome) => store.record_session_outcome(session, &outcome),
            Self::Sources(items, _) => store.append_source_items(session, run, &items).map(|_| ()),
            Self::Input {
                profile,
                item,
                already_initialized,
            } => {
                let checkpoint = SessionCheckpoint::new(
                    session.clone(),
                    STORE_FORMAT_REVISION,
                    0,
                    Vec::new(),
                    profile,
                )?;
                if !store.initialize_session(&checkpoint)? && !already_initialized {
                    let existing = store.load_session(session)?;
                    if !existing.messages().is_empty() || store.last_source_sequence(session)? > 0 {
                        return Err(runtime_error(
                            ErrorCategory::StorageFailure,
                            "session history must be explicitly restored before submitting",
                        ));
                    }
                }
                store.append_source_items(session, run, &[item]).map(|_| ())
            }
        }
    }
}

/// Process-unique runtime incarnation. Recreated runtimes (tests, restarts)
/// must not alias `RunId`/`CallId`/`ApprovalId` values, so the incarnation
/// mixes pid, wall-clock nanos, and an atomic counter.
static RUNTIME_INCARNATION: AtomicU64 = AtomicU64::new(0);

fn next_incarnation() -> u64 {
    let pid = u64::from(std::process::id());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let counter = RUNTIME_INCARNATION.fetch_add(1, Ordering::SeqCst);
    pid.rotate_left(32) ^ nanos.rotate_left(17) ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn runtime_error(category: ErrorCategory, message: &'static str) -> AgentError {
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static safe runtime message builds")
}

// A terminal may be owned by a full-screen frontend. Uncoordinated writes
// invalidate its screen buffer; retain diagnostics only for redirected stderr.
fn diagnostic(message: std::fmt::Arguments<'_>) {
    diagnostic_to(
        message,
        &mut std::io::stderr().lock(),
        std::io::IsTerminal::is_terminal(&std::io::stderr()),
    );
}

fn diagnostic_to(
    message: std::fmt::Arguments<'_>,
    writer: &mut impl std::io::Write,
    terminal: bool,
) {
    if !terminal {
        let _ = writeln!(writer, "{message}");
    }
}

impl Shared {
    fn diagnostic(&self, message: std::fmt::Arguments<'_>) {
        use std::io::Write;
        if let Ok(mut writer) = self.diagnostic_writer.lock()
            && let Some(sink) = writer.as_mut()
        {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let line = format!("timestamp_unix_s={timestamp} {message}\n");
            if sink
                .write_all(line.as_bytes())
                .and_then(|()| sink.flush())
                .is_ok()
            {
                return;
            }
            // Do not repeatedly retry a failed sink or write into a TUI terminal.
            *writer = None;
            diagnostic(format_args!("nxa-runtime: local diagnostic writer failed"));
        }
        diagnostic(message);
    }
}

impl Runtime {
    /// Read from the runtime's own lease rather than competing with it.
    pub fn session_store_handle(&self) -> Option<SessionStoreHandle> {
        self.shared.session_store.clone().map(SessionStoreHandle)
    }

    /// Opt in to sensitive reasoning events on this runtime's local data stream.
    /// Call only when that stream is owned by a trusted local presentation.
    pub fn enable_local_reasoning(&self) {
        self.shared.live_reasoning.store(true, Ordering::SeqCst);
    }

    /// Opt in for the authenticated Web run stream, never history or diagnostics.
    pub fn enable_web_reasoning(&self) {
        self.shared.live_reasoning.store(true, Ordering::SeqCst);
    }

    /// Handles one typed frontend command, including explicit bounded history
    /// listing and restoration when a store has been injected.
    pub async fn handle(&self, command: Command) -> (CommandResponse, Option<Snapshot>) {
        match command {
            Command::Submit(command) => (self.submit(command).await, None),
            Command::Cancel(command) => (self.cancel(command).await, None),
            Command::Approve(command) => (self.approve(command).await, None),
            Command::ApproveSessionDirectory(command) => {
                (self.approve_session_directory(command).await, None)
            }
            Command::Deny(command) => (self.deny(command).await, None),
            Command::GetSnapshot(command) => self.get_snapshot(command).await,
            Command::ListSessions(command) => (self.list_sessions(command).await, None),
            Command::RestoreSession(command) => (self.restore_session(command, None).await, None),
        }
    }

    /// Returns a bounded snapshot of a known run.
    pub async fn get_snapshot(
        &self,
        command: GetSnapshotCommand,
    ) -> (CommandResponse, Option<Snapshot>) {
        let state = self.shared.state.lock().await;
        if let Some(active) = state.active.as_ref()
            && active.run == command.run
        {
            let snapshot = snapshot_of_active(active);
            return (
                CommandResponse::new(
                    command.request.clone(),
                    CommandReply::Accepted,
                    Some(active.run.clone()),
                ),
                snapshot,
            );
        }
        if let Some(last) = state.last.as_ref()
            && last.run == command.run
        {
            let snapshot = snapshot_of_finished(last);
            return (
                CommandResponse::new(
                    command.request.clone(),
                    CommandReply::Accepted,
                    Some(last.run.clone()),
                ),
                snapshot,
            );
        }
        (
            CommandResponse::new(
                command.request.clone(),
                CommandReply::StaleOrUnknownTarget,
                None,
            ),
            None,
        )
    }

    /// Waits for the named run to settle; returns `None` if it is no longer retained.
    pub async fn wait_for_terminal(&self, run: &RunId) -> Option<RunOutcome> {
        loop {
            let changed = self.shared.terminal_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let state = self.shared.state.lock().await;
                if let Some(last) = state.last.as_ref().filter(|last| &last.run == run) {
                    return Some(last.outcome);
                }
                if !state
                    .active
                    .as_ref()
                    .is_some_and(|active| &active.run == run)
                {
                    return None;
                }
            }
            changed.await;
        }
    }

    /// Creates a non-owning reference without forming a runtime/tool cycle.
    pub fn downgrade(&self) -> WeakRuntime {
        WeakRuntime(Arc::downgrade(&self.shared))
    }

    /// Uses a host-resolved adapter for submissions on this handle only. The
    /// accepted run's driver owns a clone of the handle, so updating the host's
    /// selection leaves already accepted work, history, and tools untouched.
    pub fn with_provider(
        &self,
        provider: Arc<dyn ProviderPort + Send + Sync>,
    ) -> Result<Self, AgentError> {
        let capabilities = provider.capabilities();
        if !capabilities.text || (!self.shared.tools.is_empty() && !capabilities.tool_calls) {
            return Err(runtime_error(
                ErrorCategory::UnsupportedCapability,
                "provider cannot satisfy the runtime tool and text capabilities",
            ));
        }
        Ok(Self {
            shared: self.shared.clone(),
            provider_override: Some(provider),
            observer: self.observer.clone(),
            decision_provider: self.decision_provider.clone(),
            hooks: self.hooks.clone(),
            hook_reports: self.hook_reports.clone(),
            task_hooks: self.task_hooks.clone(),
            context_source: self.context_source.clone(),
            constraints: self.constraints.clone(),
            authority: self.authority.clone(),
        })
    }

    /// Attach a trusted, synchronous projection sink to submissions through
    /// this handle only. Called in sequence under the run lock: no I/O, waits
    /// for clients, runtime reentry or forwarding unprojected data to peers.
    #[must_use]
    pub fn with_event_observer(
        mut self,
        observer: impl Fn(&RunEvent) + Send + Sync + 'static,
    ) -> Self {
        self.observer = Some(Arc::new(observer));
        self
    }

    fn provider(&self) -> &Arc<dyn ProviderPort + Send + Sync> {
        self.provider_override
            .as_ref()
            .unwrap_or(&self.shared.provider)
    }

    /// Operator-only selection for new submissions through this handle.
    /// Delegated calls never fall back to manual or cached approvals.
    #[must_use]
    pub fn with_decision_provider(mut self, provider: Arc<dyn DecisionProvider>) -> Self {
        self.decision_provider = Some(provider);
        self
    }

    #[must_use]
    pub fn constrained(mut self, mut ceiling: RunConstraints) -> Self {
        if let Some(previous) = &self.constraints {
            ceiling.read_only |= previous.read_only;
            ceiling.delegate &= previous.delegate;
            ceiling.tools.retain(|name| previous.tools.contains(name));
        }
        self.constraints = Some(Arc::new(ceiling));
        self
    }

    /// A scoped initiator never borrows operator approvals. The host must
    /// provide a bounded live grant check, not a cached admission result.
    #[must_use]
    pub fn with_authority(mut self, check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let previous = self.authority.take();
        self.authority = Some(Arc::new(move || {
            previous.as_ref().is_none_or(|live| live()) && check()
        }));
        self
    }

    fn authorized(&self) -> bool {
        self.authority.as_ref().is_none_or(|check| check())
    }

    /// Install the opted-in variant of an existing delegate_start schema.
    /// Tool dispatch uses the same host port, but validates the run's schema.
    pub fn with_helper_edit_schema(mut self, spec: ToolSpec) -> Result<Self, AgentError> {
        let shared = Arc::get_mut(&mut self.shared)
            .filter(|shared| {
                shared.policy.is_development()
                    && spec.id().name() == "delegate_start"
                    && shared
                        .tools
                        .get("delegate_start")
                        .is_some_and(|tool| tool.spec.id() == spec.id())
            })
            .ok_or_else(|| {
                runtime_error(
                    ErrorCategory::InvalidInput,
                    "writable Helper tool wiring is invalid",
                )
            })?;
        let schema = CompiledSchema::compile(spec.input_schema_json())?;
        shared.helper_edit_schema = Some((spec, schema));
        Ok(self)
    }

    /// Reports whether the runtime has active or unconfirmed worker
    /// ownership. A finalized snapshot alone is insufficient for safe
    /// session reclamation because timed-out workers may remain quarantined.
    pub async fn has_unconfirmed_work(&self) -> bool {
        let state = self.shared.state.lock().await;
        state.active.is_some()
            || !state.quarantine.is_empty()
            || self.shared.side_question_active.load(Ordering::Acquire)
            || self.live_exploration_workers() > 0
    }

    /// Number of child supervisors still running or waiting for worker exit.
    pub fn live_exploration_workers(&self) -> usize {
        self.shared.exploration_workers.len()
    }

    /// Signals all live children on session shutdown, including older parents.
    pub fn stop_explorations(&self) {
        self.shared.exploration_workers.stop();
    }

    pub(crate) async fn wait_for_worker_exit(&self) {
        loop {
            let notified = self.shared.terminal_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.has_unconfirmed_work().await {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod cov_runtime_private;
#[cfg(test)]
mod tests;

/// Top-up coverage for the private state-machine steps, reached only through a
/// direct in-file call with a hand-built [`ActiveRun`].
///
/// Every fixture uses the production constructor, so the shared registry,
/// policy, and bounded channels are real; only the run state is installed by
/// hand, which is what a step observes. Each case asserts the honest outcome a
/// step records rather than only that it returned. Deterministic: fixed
/// inputs, no fixed sleeps (blocking workers are released through channels),
#[cfg(test)]
mod cov_runtime_topup_private;
