mod admission;
mod cancellation;
mod deadline;
mod execution;
mod exploration;
mod interaction;
mod persistence;
mod quarantine;
mod streaming;
mod terminal;

use super::*;
#[cfg(not(unix))]
use crate::runtime::tests::FailingStore;
use crate::runtime::tests::{open_test_session_store, stored_operations};
use nxa_core::{
    ApprovedScope, M0_REVISION, NormalizedArgs, ProviderCapabilities, TurnFinished, UsageFinality,
};
use std::sync::atomic::AtomicUsize;

/// Bounded failure backstop for a gated blocking worker: passing cases
/// release the worker immediately.
const GATE_WAIT: Duration = Duration::from_secs(5);
/// Bounded failure backstop for the control flusher observing a vanished
/// consumer.
const FLUSH_WAIT: Duration = Duration::from_secs(5);

/// Entry/release gate for one blocking worker double. Entry is observed
/// through the asynchronous receiver and release through the synchronous
/// sender, so no test sleeps to order a worker step.
struct Gate {
    entered: mpsc::UnboundedSender<()>,
    release: StdMutex<std::sync::mpsc::Receiver<()>>,
}

/// The test-side handles of one gate.
struct GateHandle {
    entered: mpsc::UnboundedReceiver<()>,
    release: std::sync::mpsc::Sender<()>,
}

impl Gate {
    fn wait(&self) {
        let _ = self.entered.send(());
        let release = self
            .release
            .lock()
            .expect("gate release lock is never poisoned by a test");
        let _ = release.recv_timeout(GATE_WAIT);
    }
}

fn gate() -> (Gate, GateHandle) {
    let (entered_tx, entered_rx) = mpsc::unbounded_channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    (
        Gate {
            entered: entered_tx,
            release: StdMutex::new(release_rx),
        },
        GateHandle {
            entered: entered_rx,
            release: release_tx,
        },
    )
}

/// Waits for the worker to enter its blocking section, then releases it.
async fn await_worker(handle: &mut GateHandle) {
    handle
        .entered
        .recv()
        .await
        .expect("the worker enters its blocking section");
    handle
        .release
        .send(())
        .expect("the worker release channel accepts a release");
}

/// Scripted provider double: one complete event batch per call, with an
/// optional gate that keeps a worker deterministically live.
struct ScriptedProvider {
    reduce_reasoning: AtomicBool,
    calls: AtomicUsize,
    requests: StdMutex<Vec<ModelRequest>>,
    script: StdMutex<VecDeque<Vec<ProviderEvent>>>,
    gate: Option<Gate>,
}

impl ScriptedProvider {
    fn new(script: Vec<Vec<ProviderEvent>>) -> Self {
        Self {
            reduce_reasoning: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            script: StdMutex::new(script.into()),
            gate: None,
        }
    }

    fn gated(script: Vec<Vec<ProviderEvent>>, gate: Gate) -> Self {
        Self {
            reduce_reasoning: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            requests: StdMutex::new(Vec::new()),
            script: StdMutex::new(script.into()),
            gate: Some(gate),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl ProviderPort for ScriptedProvider {
    fn can_reduce_reasoning(&self, _: &RunId) -> bool {
        self.reduce_reasoning.load(Ordering::Relaxed)
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            text: true,
            streaming: true,
            tool_calls: true,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }

    fn stream(&self, request: &ModelRequest, _context: &ProviderContext) -> Vec<ProviderEvent> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests.lock().unwrap().push(request.clone());
        if let Some(gate) = &self.gate {
            gate.wait();
        }
        self.script
            .lock()
            .expect("script mutex is never poisoned by a test")
            .pop_front()
            .unwrap_or_else(|| stop_turn("script exhausted"))
    }
}

/// Tool double with an execution counter, a fixed observed success, and an
/// optional gate that keeps the worker live until released.
struct ScriptedTool {
    spec: ToolSpec,
    executed: AtomicUsize,
    outcome: ToolOutcome,
    gate: Option<Gate>,
}

impl ScriptedTool {
    fn new(name: &str, gate: Option<Gate>) -> Self {
        Self {
            spec: ToolSpec::new(
                ToolId::new(name, M0_REVISION).expect("valid tool identity"),
                format!("test double for {name}"),
                r#"{"type":"object"}"#,
            )
            .expect("valid tool spec"),
            executed: AtomicUsize::new(0),
            outcome: ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                "test double executed",
                false,
            )
            .expect("valid tool outcome"),
            gate,
        }
    }

    fn execution_count(&self) -> usize {
        self.executed.load(Ordering::SeqCst)
    }
}

impl ToolPort for ScriptedTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _call: &ToolCall, _context: &ToolContext) -> ToolOutcome {
        self.executed.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = &self.gate {
            gate.wait();
        }
        self.outcome.clone()
    }
}

struct UnavailableBackendTool {
    spec: ToolSpec,
    executed: AtomicUsize,
    ready: AtomicBool,
}

impl UnavailableBackendTool {
    fn new(name: &str) -> Self {
        Self {
            spec: ToolSpec::new(
                ToolId::new(name, M0_REVISION).expect("valid tool identity"),
                format!("unavailable backend double for {name}"),
                r#"{"type":"object"}"#,
            )
            .expect("valid tool spec"),
            executed: AtomicUsize::new(0),
            ready: AtomicBool::new(false),
        }
    }

    fn execution_count(&self) -> usize {
        self.executed.load(Ordering::SeqCst)
    }
}

impl ToolPort for UnavailableBackendTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _call: &ToolCall, _context: &ToolContext) -> ToolOutcome {
        self.executed.fetch_add(1, Ordering::SeqCst);
        self.ready.store(false, Ordering::SeqCst);
        ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            "test double executed against an unavailable backend",
            false,
        )
        .expect("valid tool outcome")
    }

    fn backend_state(&self) -> BackendState {
        if self.ready.load(Ordering::SeqCst) {
            BackendState::Ready
        } else {
            BackendState::Unavailable
        }
    }
}

/// Real runtime over hand-installed run state, plus its event receivers and
/// inspectable doubles.
struct Bed {
    runtime: Runtime,
    shared: Arc<Shared>,
    data: mpsc::Receiver<RunEvent>,
    control: mpsc::Receiver<RunEvent>,
    provider: Arc<ScriptedProvider>,
    read: Arc<ScriptedTool>,
    write: Arc<ScriptedTool>,
}

fn make_bed(
    limits: Limits,
    has_approval_handler: bool,
    script: Vec<Vec<ProviderEvent>>,
    provider_gate: Option<Gate>,
    read_gate: Option<Gate>,
) -> Bed {
    let provider = Arc::new(match provider_gate {
        Some(gate) => ScriptedProvider::gated(script, gate),
        None => ScriptedProvider::new(script),
    });
    // The gate belongs to `host_read`: the automatic read tool is the one
    // an executed-call fixture dispatches, so that is where a live worker
    // is created deterministically.
    let read = Arc::new(ScriptedTool::new("host_read", read_gate));
    let write = Arc::new(ScriptedTool::new("host_write", None));
    let tools = vec![
        ToolRegistration::read(read.clone()),
        ToolRegistration::mutation(write.clone()),
    ];
    let (runtime, streams) = Runtime::try_new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler,
        },
        provider.clone(),
        tools,
    )
    .expect("test wiring is valid");
    let shared = runtime.shared.clone();
    Bed {
        runtime,
        shared,
        data: streams.data,
        control: streams.control,
        provider,
        read,
        write,
    }
}

fn test_rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime builds")
}

fn run_id(tag: &str) -> RunId {
    RunId::new(format!("run-{tag}")).expect("valid run id")
}

fn turn_id(tag: &str) -> TurnId {
    TurnId::new(format!("turn-{tag}")).expect("valid turn id")
}

fn call_id(tag: &str) -> CallId {
    CallId::new(format!("call-{tag}")).expect("valid call id")
}

fn approval_id(tag: &str) -> ApprovalId {
    ApprovalId::new(format!("approval-{tag}")).expect("valid approval id")
}

fn tool_id(name: &str) -> ToolId {
    ToolId::new(name, M0_REVISION).expect("valid tool identity")
}

fn session_id() -> SessionId {
    SessionId::new("sess-cov-topup").expect("valid session id")
}

fn stop_turn(text: &str) -> Vec<ProviderEvent> {
    vec![
        ProviderEvent::TextDelta {
            item_key: "item-0".to_owned(),
            text: text.to_owned(),
        },
        ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            Usage::new(None, None, UsageFinality::Final),
            None,
        )),
    ]
}

fn started_payload() -> EventPayload {
    EventPayload::RunStarted {
        request: RequestId::new("req-cov-topup").expect("valid request id"),
    }
}

fn usage_payload() -> EventPayload {
    EventPayload::UsageUpdated(Usage::new(Some(1), Some(2), UsageFinality::Final))
}

fn read_call(run: &RunId, call: CallId) -> ToolCall {
    ToolCall::new(
        run.clone(),
        turn_id("topup"),
        call,
        tool_id("host_read"),
        NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid arguments"),
    )
}

fn write_call(run: &RunId, call: CallId) -> ToolCall {
    ToolCall::new(
        run.clone(),
        turn_id("topup"),
        call,
        tool_id("host_write"),
        NormalizedArgs::new(r#"{"path":"dst"}"#).expect("valid arguments"),
    )
}

fn current_call(call: &ToolCall, binding: Option<ApprovalBinding>) -> CurrentCall {
    CurrentCall {
        call: call.clone(),
        item_key: "item-0".to_owned(),
        provider_ref: "prov-ref-0".to_owned(),
        binding,
        dispatched: false,
    }
}

fn binding_for(
    run: &RunId,
    call: &ToolCall,
    approval: ApprovalId,
    expires_at_elapsed: Duration,
) -> ApprovalBinding {
    ApprovalBinding::new(
        approval,
        run.clone(),
        call.call().clone(),
        call.tool().clone(),
        call.args().clone(),
        ApprovedScope::new("path:dst").expect("valid approved scope"),
        expires_at_elapsed,
        M0_REVISION,
    )
}

/// A live run with a fresh deadline and no admitted work.
fn active_for(run: &RunId) -> ActiveRun {
    let now = StdInstant::now();
    ActiveRun {
        task_hooks: Arc::default(),
        task_reports: None,
        model_hooks_present: false,
        authority: None,
        constraints: None,
        observer: None,
        hook_budget: Default::default(),
        hook_turns: 0,
        run_instructions: None,
        context_management: nxa_core::ContextManagementSettings::default(),
        summary_context_management: None,
        summary_max_output_tokens: None,
        reasoning_replay_policy: nxa_core::ReasoningReplayPolicy::Required,
        background_summary: None,
        derived_memory: None,
        pending_compaction: None,
        input_estimate: 0,
        token_estimator: TokenEstimator::default(),
        summary_token_estimator: TokenEstimator::default(),
        instruction_bytes: 0,
        context_note: String::new(),
        context_note_bytes: 0,
        phase: RunState::Preparing,
        run: run.clone(),
        run_n: 1,
        session: session_id(),
        request: RequestId::new("req-cov-topup").expect("valid request id"),
        profile: "cov-profile".to_owned(),
        read_only: false,
        allow_helper_edits: false,
        child_follow_up: false,
        command_follow_up: false,
        started: now,
        deadline: now + Duration::from_secs(60),
        token: CancellationToken::new(),
        wake: Arc::new(Notify::new()),
        cancelled: false,
        turn_seq: 0,
        call_seq: 0,
        approval_seq: 0,
        turns_used: 0,
        calls_used: 0,
        output_limit_recovery_used: false,
        pending_output_retry: None,
        response_recovery_note: None,
        access_failure_attempts: 0,
        continuation: None,
        conversation: Vec::new(),
        steering: VecDeque::new(),
        explorations: Default::default(),
        source_cursor: 0,
        history_len: 0,
        inherited_history: false,
        initial_context_reduction: None,
        pending_omission_items: 0,
        queue: VecDeque::new(),
        current: None,
        dispatched_calls: HashSet::new(),
        pending: HashMap::new(),
        run_tool_grants: HashMap::new(),
        decided: HashMap::new(),
        outcomes: Vec::new(),
        outcome_slot: None,
        next_seq: 0,
        last_seq: None,
        pending_text: None,
        data_dropped: false,
        sequence_exhausted: false,
        last_usage: None,
        published_usage: None,
        force_terminal: None,
        authority_withdrawn: false,
        terminal: None,
        terminal_error: None,
        persistence_error: None,
        session_size_warning: false,
        delivery_closed: false,
        finished_sent: false,
    }
}

async fn install(bed: &Bed, active: ActiveRun) {
    let mut state = bed.shared.state.lock().await;
    state.active = Some(active);
}

/// Reads one value out of the retained run state, or `None` once the
/// runtime no longer owns a run.
async fn inspect<T>(bed: &Bed, read: impl FnOnce(&ActiveRun) -> T) -> Option<T> {
    let state = bed.shared.state.lock().await;
    state.active.as_ref().map(read)
}

/// The recorded `(status, effect, content)` of a step's pending outcome.
fn recorded(active: &ActiveRun) -> (ExecutionStatus, EffectState, String) {
    let (_, outcome) = active
        .outcome_slot
        .clone()
        .expect("the step records exactly one outcome");
    (
        outcome.status(),
        outcome.effect(),
        outcome.content().to_owned(),
    )
}

fn assert_cancelled(step: Result<RunState, Terminal>) {
    let Err(terminal) = step else {
        panic!("a step for a run the state does not own never advances the phase");
    };
    assert_eq!(terminal.outcome, RunOutcome::Cancelled);
    assert!(
        terminal.error.is_none(),
        "an unowned run is a bare cancellation, not a fabricated failure"
    );
}

fn assert_limit(step: Result<RunState, Terminal>, message: &str) {
    let Err(terminal) = step else {
        panic!("an exhausted budget never advances the phase");
    };
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    let error = terminal.error.expect("a limit outcome keeps its cause");
    assert_eq!(error.category(), ErrorCategory::ResourceLimit);
    assert_eq!(error.message(), message);
    assert_eq!(error.retry(), RetryGuidance::DoNotRetry);
}

fn output_limit_turn() -> Vec<ProviderEvent> {
    vec![ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
        FinishReason::OutputLimit,
        Usage::new(Some(3), Some(4), UsageFinality::Final),
        None,
    ))]
}

#[derive(Clone, Default)]
struct DiagnosticCapture(Arc<StdMutex<Vec<u8>>>);

impl std::io::Write for DiagnosticCapture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn archive_tool_turn(tool: &str, args: &str) -> Vec<ProviderEvent> {
    let candidate =
        CallCandidate::new("item-0", "prov-ref-0", tool, args).expect("valid candidate");
    vec![
        ProviderEvent::ToolCallReady(candidate),
        ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
            FinishReason::ToolCalls,
            Usage::new(None, None, UsageFinality::Final),
            None,
        )),
    ]
}

struct ArchiveFollowupProvider {
    calls: AtomicUsize,
}

impl ProviderPort for ArchiveFollowupProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            text: true,
            streaming: true,
            tool_calls: true,
            structured_output: false,
            usage_reporting: false,
            max_context_items: None,
            max_output_bytes: None,
        }
    }

    fn stream(&self, request: &ModelRequest, _context: &ProviderContext) -> Vec<ProviderEvent> {
        match self.calls.fetch_add(1, Ordering::SeqCst) {
            // Command output is the stable first-exposure projection that
            // carries an archive reference; complete reads stay full so a
            // growing transcript remains cacheable.
            0 => archive_tool_turn("host_exec", r#"{"argv":["first"]}"#),
            1 => archive_tool_turn("host_exec", r#"{"argv":["second"]}"#),
            2 => {
                let output_ref = request
                    .conversation()
                    .iter()
                    .find_map(|item| {
                        let ModelContextItem::ToolResult { outcome, .. } = item else {
                            return None;
                        };
                        let rest = outcome.content().split_once("output_ref=")?.1;
                        Some(rest.split_whitespace().next()?.to_owned())
                    })
                    .expect("the old result carries a retrieval reference");
                let args = format!(r#"{{"output_ref":"{output_ref}","query":"middle-marker"}}"#);
                archive_tool_turn("host_archive", &args)
            }
            _ => stop_turn("archive inspected"),
        }
    }
}
