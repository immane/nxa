mod admission;
mod approval;
mod cancellation;
mod deadline;
mod execution;
mod interaction;
mod persistence;
mod quarantine;
mod streaming;
mod terminal;

mod decision_tests;
mod profile_tests;

use super::*;
use crate::transport::event_is_live;
use nxa_core::{ApprovedScope, ProviderCapabilities};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::AtomicUsize;

#[cfg(unix)]
pub(super) fn open_test_session_store(directory: &std::path::Path) -> Box<dyn SessionStore + Send> {
    Box::new(
        nxa_session::DirectorySessionStore::open_append_only(directory)
            .expect("revision-6 session store opens"),
    )
}

#[cfg(not(unix))]
pub(super) fn open_test_session_store(directory: &std::path::Path) -> Box<dyn SessionStore + Send> {
    let local = directory.join("local-app-data");
    let project = directory.join("project");
    std::fs::create_dir_all(&local).expect("synthetic local app data");
    std::fs::create_dir_all(&project).expect("synthetic project checkout");
    Box::new(
        nxa_session::WindowsManagedStore::open_at_for_tests(&local, &project)
            .expect("revision-6 Windows session store opens"),
    )
}

#[cfg(unix)]
pub(super) fn stored_operations(directory: &std::path::Path) -> String {
    let directories = std::fs::read_dir(directory.join("sessions"))
        .expect("revision-6 sessions directory is readable")
        .map(|entry| entry.expect("session entry is readable").path())
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    assert_eq!(directories.len(), 1, "fixture has one session log");
    std::fs::read_to_string(directories[0].join("events.jsonl"))
        .expect("revision-6 session log is readable")
}

#[cfg(not(unix))]
pub(super) fn stored_operations(directory: &std::path::Path) -> String {
    let root = directory.join("local-app-data/nxa/sessions");
    let checkout = std::fs::read_dir(&root)
        .expect("managed checkout root is readable")
        .next()
        .expect("managed checkout entry exists")
        .expect("managed checkout entry is readable")
        .path();
    let sessions = checkout.join("v6/sessions");
    let body = std::fs::read_dir(&sessions)
        .expect("managed sessions root is readable")
        .next()
        .expect("managed session entry exists")
        .expect("managed session entry is readable")
        .path()
        .join("events.jsonl");
    std::fs::read_to_string(body).expect("revision-6 session log is readable")
}

#[cfg(not(unix))]
pub(super) struct FailingStore {
    inner: Box<dyn SessionStore + Send>,
    fail_intent: bool,
    fail_outcome: bool,
}

#[cfg(not(unix))]
impl FailingStore {
    pub(super) fn new(
        inner: Box<dyn SessionStore + Send>,
        fail_intent: bool,
        fail_outcome: bool,
    ) -> Self {
        Self {
            inner,
            fail_intent,
            fail_outcome,
        }
    }

    fn failure() -> nxa_core::AgentError {
        nxa_core::AgentError::new(
            nxa_core::ErrorCategory::StorageFailure,
            "injected session store failure",
            nxa_core::RetryGuidance::DoNotRetry,
        )
        .expect("static failure diagnostic")
    }
}

#[cfg(not(unix))]
impl SessionStore for FailingStore {
    fn list_sessions(
        &self,
        limit: usize,
    ) -> Result<Vec<nxa_core::SessionMetadata>, nxa_core::AgentError> {
        self.inner.list_sessions(limit)
    }

    fn load_session(
        &self,
        id: &SessionId,
    ) -> Result<nxa_core::SessionCheckpoint, nxa_core::AgentError> {
        self.inner.load_session(id)
    }

    fn save_checkpoint(
        &mut self,
        checkpoint: &nxa_core::SessionCheckpoint,
    ) -> Result<(), nxa_core::AgentError> {
        self.inner.save_checkpoint(checkpoint)
    }

    fn initialize_session(
        &mut self,
        checkpoint: &nxa_core::SessionCheckpoint,
    ) -> Result<bool, nxa_core::AgentError> {
        self.inner.initialize_session(checkpoint)
    }

    fn prepare_restore(&mut self, id: &SessionId) -> Result<(), nxa_core::AgentError> {
        self.inner.prepare_restore(id)
    }

    fn take_size_warning(&mut self, id: &SessionId) -> bool {
        self.inner.take_size_warning(id)
    }

    fn record_intent(
        &mut self,
        intent: &nxa_core::ToolIntentRecord,
    ) -> Result<(), nxa_core::AgentError> {
        if self.fail_intent {
            return Err(Self::failure());
        }
        self.inner.record_intent(intent)
    }

    fn record_session_intent(
        &mut self,
        id: &SessionId,
        intent: &nxa_core::ToolIntentRecord,
    ) -> Result<(), nxa_core::AgentError> {
        if self.fail_intent {
            return Err(Self::failure());
        }
        self.inner.record_session_intent(id, intent)
    }

    fn record_outcome(
        &mut self,
        outcome: &nxa_core::ToolOutcomeRecord,
    ) -> Result<(), nxa_core::AgentError> {
        if self.fail_outcome {
            return Err(Self::failure());
        }
        self.inner.record_outcome(outcome)
    }

    fn record_session_outcome(
        &mut self,
        id: &SessionId,
        outcome: &nxa_core::ToolOutcomeRecord,
    ) -> Result<(), nxa_core::AgentError> {
        if self.fail_outcome {
            return Err(Self::failure());
        }
        self.inner.record_session_outcome(id, outcome)
    }

    fn delete_session(&mut self, id: &SessionId) -> Result<(), nxa_core::AgentError> {
        self.inner.delete_session(id)
    }

    fn finish_restore(&mut self, id: &SessionId, accepted: bool) {
        self.inner.finish_restore(id, accepted)
    }

    fn restore_window(
        &self,
        id: &SessionId,
        max_items: usize,
        max_bytes: usize,
    ) -> Result<Option<(Vec<nxa_core::SourceRecord>, usize)>, nxa_core::AgentError> {
        self.inner.restore_window(id, max_items, max_bytes)
    }

    fn append_source_record(
        &mut self,
        record: &nxa_core::SourceRecord,
    ) -> Result<(), nxa_core::AgentError> {
        self.inner.append_source_record(record)
    }

    fn load_source_records(
        &self,
        id: &SessionId,
        after: u64,
        limit: usize,
    ) -> Result<Vec<nxa_core::SourceRecord>, nxa_core::AgentError> {
        self.inner.load_source_records(id, after, limit)
    }

    fn last_source_sequence(&self, id: &SessionId) -> Result<u64, nxa_core::AgentError> {
        self.inner.last_source_sequence(id)
    }

    fn append_source_items(
        &mut self,
        id: &SessionId,
        run: &RunId,
        items: &[ModelContextItem],
    ) -> Result<u64, nxa_core::AgentError> {
        self.inner.append_source_items(id, run, items)
    }
}

pub(super) struct FakeProvider {
    pub(super) calls: AtomicUsize,
    script: StdMutex<VecDeque<Vec<ProviderEvent>>>,
    delay: Duration,
}

impl FakeProvider {
    pub(super) fn new(script: Vec<Vec<ProviderEvent>>) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            script: StdMutex::new(script.into()),
            delay: Duration::ZERO,
        }
    }

    fn with_delay(script: Vec<Vec<ProviderEvent>>, delay: Duration) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            script: StdMutex::new(script.into()),
            delay,
        }
    }

    pub(super) fn stop_turn(text: &str) -> Vec<ProviderEvent> {
        vec![
            ProviderEvent::TextDelta {
                item_key: "item-0".to_owned(),
                text: text.to_owned(),
            },
            ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
                FinishReason::Stop,
                Usage::new(None, None, nxa_core::UsageFinality::Final),
                None,
            )),
        ]
    }

    pub(super) fn tool_turn(candidates: Vec<CallCandidate>) -> Vec<ProviderEvent> {
        let mut events: Vec<ProviderEvent> = candidates
            .into_iter()
            .map(ProviderEvent::ToolCallReady)
            .collect();
        events.push(ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
            FinishReason::ToolCalls,
            Usage::new(None, None, nxa_core::UsageFinality::Final),
            None,
        )));
        events
    }

    fn partial_only_turn() -> Vec<ProviderEvent> {
        vec![
            ProviderEvent::ToolCallDelta {
                item_key: "item-0".to_owned(),
                assembled_bytes: 12,
            },
            ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
                FinishReason::Stop,
                Usage::new(None, None, nxa_core::UsageFinality::Final),
                None,
            )),
        ]
    }
}

impl ProviderPort for FakeProvider {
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

    fn stream(&self, _request: &ModelRequest, _context: &ProviderContext) -> Vec<ProviderEvent> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        self.script
            .lock()
            .expect("script readable")
            .pop_front()
            .unwrap_or_else(|| Self::stop_turn("idle"))
    }
}

struct ContextCheckingProvider {
    inner: FakeProvider,
    bound: usize,
    largest: AtomicUsize,
}

impl ProviderPort for ContextCheckingProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        let items = request.conversation();
        assert!(items.len() <= self.bound);
        assert!(conversation_bytes(items) <= nxa_core::MAX_CONVERSATION_BYTES);
        assert!(matches!(&items[0], ModelContextItem::UserText(_)));
        self.largest.fetch_max(items.len(), Ordering::SeqCst);
        let mut calls = HashMap::new();
        for item in items {
            match item {
                ModelContextItem::AssistantCall {
                    call,
                    item_key,
                    provider_ref,
                    ..
                } => {
                    assert!(
                        calls
                            .insert(call.call(), (item_key, provider_ref, call.tool()))
                            .is_none()
                    );
                }
                ModelContextItem::ToolResult {
                    call,
                    item_key,
                    provider_ref,
                    tool,
                    ..
                } => {
                    assert_eq!(calls.remove(call), Some((item_key, provider_ref, tool)));
                }
                _ => {}
            }
        }
        assert!(calls.is_empty(), "requests never contain unmatched calls");
        self.inner.stream(request, context)
    }
}

struct PanicProvider;

impl ProviderPort for PanicProvider {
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

    fn stream(&self, _request: &ModelRequest, _context: &ProviderContext) -> Vec<ProviderEvent> {
        panic!("provider worker panic")
    }
}

pub(super) struct FakeTool {
    spec: ToolSpec,
    executed: AtomicUsize,
    seen_args: StdMutex<Vec<String>>,
    outcome: ToolOutcome,
    delay: Duration,
    run_approval: bool,
}

impl FakeTool {
    pub(super) fn succeeding(name: &str, revision: u32) -> Self {
        Self::with_outcome(
            name,
            revision,
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                "ok",
                false,
            )
            .expect("fake outcome builds"),
        )
    }

    fn with_outcome(name: &str, revision: u32, outcome: ToolOutcome) -> Self {
        Self {
            spec: ToolSpec::new(
                ToolId::new(name, revision).expect("valid"),
                format!("fake {name}"),
                r#"{"type":"object"}"#,
            )
            .expect("fake spec builds"),
            executed: AtomicUsize::new(0),
            seen_args: StdMutex::new(Vec::new()),
            outcome,
            delay: Duration::ZERO,
            run_approval: false,
        }
    }

    fn slow(name: &str, delay: Duration) -> Self {
        let mut tool = Self::succeeding(name, nxa_core::M0_REVISION);
        tool.delay = delay;
        tool
    }
}

impl ToolPort for FakeTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn allows_run_approval(&self) -> bool {
        self.run_approval
    }

    fn execute(&self, call: &ToolCall, _context: &ToolContext) -> ToolOutcome {
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        self.executed.fetch_add(1, Ordering::SeqCst);
        self.seen_args
            .lock()
            .expect("args readable")
            .push(call.args().as_str().to_owned());
        self.outcome.clone()
    }
}

struct PanicTool {
    spec: ToolSpec,
}

impl PanicTool {
    fn new(name: &str) -> Self {
        Self {
            spec: ToolSpec::new(
                ToolId::new(name, nxa_core::M0_REVISION).expect("valid"),
                "panicking fake",
                r#"{"type":"object"}"#,
            )
            .expect("spec builds"),
        }
    }
}

impl ToolPort for PanicTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _call: &ToolCall, _context: &ToolContext) -> ToolOutcome {
        panic!("tool worker panic")
    }
}

struct BlockingTool {
    spec: ToolSpec,
    entered: std::sync::mpsc::Sender<()>,
    release: StdMutex<std::sync::mpsc::Receiver<()>>,
    executions: AtomicUsize,
}

impl BlockingTool {
    fn new() -> (
        Self,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        (
            Self {
                spec: ToolSpec::new(
                    ToolId::new("host_read", nxa_core::M0_REVISION).expect("valid"),
                    "blocking fake",
                    r#"{"type":"object"}"#,
                )
                .expect("spec builds"),
                entered: entered_tx,
                release: StdMutex::new(release_rx),
                executions: AtomicUsize::new(0),
            },
            entered_rx,
            release_tx,
        )
    }
}

impl ToolPort for BlockingTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        self.executions.fetch_add(1, Ordering::SeqCst);
        let _ = self.entered.send(());
        let release = self.release.lock().expect("release lock");
        let _ = release.recv_timeout(Duration::from_secs(5));
        if context.is_cancelled() {
            cancelled_outcome("blocked tool observed cancellation")
        } else {
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                "late ok",
                false,
            )
            .expect("outcome builds")
        }
    }
}

struct BlockingProvider {
    entered: std::sync::mpsc::Sender<()>,
    release: StdMutex<std::sync::mpsc::Receiver<()>>,
    calls: AtomicUsize,
}

impl BlockingProvider {
    fn new() -> (
        Self,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        (
            Self {
                entered: entered_tx,
                release: StdMutex::new(release_rx),
                calls: AtomicUsize::new(0),
            },
            entered_rx,
            release_tx,
        )
    }
}

impl ProviderPort for BlockingProvider {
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

    fn stream(&self, _request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call > 0 {
            return FakeProvider::stop_turn("later");
        }
        let _ = self.entered.send(());
        let release = self.release.lock().expect("release lock");
        let _ = release.recv_timeout(Duration::from_secs(5));
        if context.is_cancelled() {
            vec![ProviderEvent::Failed(
                AgentError::new(
                    ErrorCategory::Cancelled,
                    "blocked provider observed cancellation",
                    RetryGuidance::DoNotRetry,
                )
                .expect("error builds"),
            )]
        } else {
            FakeProvider::stop_turn("late")
        }
    }
}

struct BlockingAfterToolProvider {
    entered: std::sync::mpsc::Sender<()>,
    release: StdMutex<std::sync::mpsc::Receiver<()>>,
    calls: AtomicUsize,
}

impl BlockingAfterToolProvider {
    fn new() -> (
        Self,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        (
            Self {
                entered: entered_tx,
                release: StdMutex::new(release_rx),
                calls: AtomicUsize::new(0),
            },
            entered_rx,
            release_tx,
        )
    }
}

impl ProviderPort for BlockingAfterToolProvider {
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

    fn stream(&self, _request: &ModelRequest, _context: &ProviderContext) -> Vec<ProviderEvent> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"src"}"#)]);
        }
        let _ = self.entered.send(());
        let release = self.release.lock().expect("release lock");
        let _ = release.recv_timeout(Duration::from_secs(5));
        FakeProvider::stop_turn("after tool")
    }
}

struct Bed {
    runtime: Runtime,
    data: mpsc::Receiver<RunEvent>,
    control: mpsc::Receiver<RunEvent>,
    provider: Arc<FakeProvider>,
    read_tool: Arc<FakeTool>,
    write_tool: Arc<FakeTool>,
}

struct Collected {
    data: Vec<RunEvent>,
    control: Vec<RunEvent>,
}

fn bed_with(
    script: Vec<Vec<ProviderEvent>>,
    config: RuntimeConfig,
    slow_provider: Duration,
) -> Bed {
    let provider = Arc::new(FakeProvider::with_delay(script, slow_provider));
    let read_tool = Arc::new(FakeTool::succeeding("host_read", nxa_core::M0_REVISION));
    let write_tool = Arc::new(FakeTool::succeeding("host_write", nxa_core::M0_REVISION));
    let tools = vec![
        ToolRegistration::read(read_tool.clone()),
        ToolRegistration::mutation(write_tool.clone()),
    ];
    let (runtime, streams) = Runtime::new(config, provider.clone(), tools);
    Bed {
        runtime,
        data: streams.data,
        control: streams.control,
        provider,
        read_tool,
        write_tool,
    }
}

fn test_rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime builds")
}

fn quick_config() -> RuntimeConfig {
    RuntimeConfig {
        limits: Limits::m0_test(),
        policy: Policy::m0_test(),
        has_approval_handler: true,
    }
}

fn submit_cmd(tag: &str) -> SubmitCommand {
    SubmitCommand::new(
        RequestId::new(format!("req-{tag}")).expect("valid"),
        SessionId::new("sess-1").expect("valid"),
        "do work",
        "test-profile",
    )
    .expect("submit builds")
}

async fn collect_until_finished(
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
) -> (Collected, RunFinished) {
    let mut datas = Vec::new();
    let mut controls = Vec::new();
    let finished = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                event = data.recv() => {
                    if let Some(event) = event {
                        datas.push(event);
                    }
                }
                event = control.recv() => {
                    match event {
                        Some(event) => {
                            let terminal = matches!(
                                event.payload(),
                                EventPayload::RunFinished(_)
                            );
                            let finished = if terminal {
                                match event.payload() {
                                    EventPayload::RunFinished(finished) => Some(finished.clone()),
                                    _ => None,
                                }
                            } else {
                                None
                            };
                            controls.push(event);
                            if let Some(finished) = finished {
                                break finished;
                            }
                        }
                        None => panic!("control channel closed before terminal"),
                    }
                }
            }
        }
    })
    .await
    .expect("run reaches terminal promptly");
    while let Ok(event) = data.try_recv() {
        datas.push(event);
    }
    (
        Collected {
            data: datas,
            control: controls,
        },
        finished,
    )
}

async fn collect_until_approval_or_finished(
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
) -> Collected {
    let mut datas = Vec::new();
    let mut controls = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                event = data.recv() => {
                    if let Some(event) = event {
                        datas.push(event);
                    }
                }
                event = control.recv() => {
                    match event {
                        Some(event) => {
                            let stop = matches!(
                                event.payload(),
                                EventPayload::ApprovalRequired(_)
                                    | EventPayload::RunFinished(_)
                            );
                            controls.push(event);
                            if stop {
                                break;
                            }
                        }
                        None => panic!("control channel closed"),
                    }
                }
            }
        }
    })
    .await
    .expect("approval or terminal arrives promptly");
    Collected {
        data: datas,
        control: controls,
    }
}

async fn collect_until_tool_started(
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
) -> Collected {
    let mut datas = Vec::new();
    let mut controls = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                event = data.recv() => {
                    if let Some(event) = event {
                        datas.push(event);
                    }
                }
                event = control.recv() => {
                    match event {
                        Some(event) => {
                            let stop = matches!(
                                event.payload(),
                                EventPayload::ToolStarted(_) | EventPayload::RunFinished(_)
                            );
                            controls.push(event);
                            if stop {
                                break;
                            }
                        }
                        None => panic!("control channel closed"),
                    }
                }
            }
        }
    })
    .await
    .expect("tool start arrives promptly");
    Collected {
        data: datas,
        control: controls,
    }
}

fn candidate(tool: &str, args: &str) -> CallCandidate {
    CallCandidate::new("item-0", "prov-ref-0", tool, args).expect("valid")
}

fn tool_started_calls(collected: &Collected) -> Vec<CallId> {
    collected
        .control
        .iter()
        .filter_map(|event| match event.payload() {
            EventPayload::ToolStarted(info) => Some(info.call.clone()),
            _ => None,
        })
        .collect()
}

fn tool_finished_map(collected: &Collected) -> HashMap<CallId, ToolOutcome> {
    collected
        .control
        .iter()
        .filter_map(|event| match event.payload() {
            EventPayload::ToolFinished(info) => Some((info.call.clone(), info.outcome.clone())),
            _ => None,
        })
        .collect()
}

fn find_approval(collected: &Collected) -> (ApprovalId, CallId) {
    collected
        .control
        .iter()
        .find_map(|event| match event.payload() {
            EventPayload::ApprovalRequired(notice) => {
                Some((notice.approval.clone(), notice.call.clone()))
            }
            _ => None,
        })
        .expect("approval requested")
}

fn check_tool_approval_lifetime(session_grant: bool) {
    let mut first = FakeTool::succeeding("plugin_test_first", nxa_core::M0_REVISION);
    first.run_approval = true;
    let first = Arc::new(first);
    let other = Arc::new(FakeTool::succeeding(
        "plugin_test_other",
        nxa_core::M0_REVISION,
    ));
    let candidate = |key, tool, args| CallCandidate::new(key, key, tool, args).unwrap();
    let (runtime, mut streams) = Runtime::new(
        quick_config(),
        Arc::new(FakeProvider::new(vec![
            FakeProvider::tool_turn(vec![
                candidate("first", "plugin_test_first", r#"{"value":1}"#),
                candidate("again", "plugin_test_first", r#"{"value":2}"#),
                candidate("other", "plugin_test_other", "{}"),
            ]),
            FakeProvider::stop_turn("done"),
            FakeProvider::tool_turn(vec![candidate("new", "plugin_test_first", "{}")]),
            FakeProvider::stop_turn("done"),
            FakeProvider::tool_turn(vec![candidate("other-session", "plugin_test_first", "{}")]),
            FakeProvider::stop_turn("done"),
            FakeProvider::tool_turn(vec![candidate("scoped", "plugin_test_first", "{}")]),
            FakeProvider::stop_turn("done"),
        ])),
        vec![
            ToolRegistration::mutation(first.clone()),
            ToolRegistration::mutation(other.clone()),
        ],
    );
    async fn next_notice(control: &mut mpsc::Receiver<RunEvent>) -> ApprovalNotice {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = control.recv().await.unwrap();
                if let EventPayload::ApprovalRequired(notice) = event.payload() {
                    break notice.clone();
                }
                assert!(!matches!(event.payload(), EventPayload::RunFinished(_)));
            }
        })
        .await
        .unwrap()
    }
    test_rt().block_on(async {
        let reply = runtime.submit(submit_cmd("run-tool-first")).await;
        let command = |notice: &ApprovalNotice| ApproveCommand {
            request: RequestId::new("run-tool-decision").unwrap(),
            run: reply.run().unwrap().clone(),
            call: notice.call.clone(),
            approval: notice.approval.clone(),
        };
        let notice = next_notice(&mut streams.control).await;
        assert!(notice.run_tool);
        let reply = if session_grant {
            runtime.approve_session_tool(command(&notice)).await
        } else {
            runtime.approve_run_tool(command(&notice)).await
        };
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let notice = next_notice(&mut streams.control).await;
        assert!(!notice.run_tool);
        assert_eq!(first.executed.load(Ordering::SeqCst), 2);
        assert_eq!(
            runtime.approve_run_tool(command(&notice)).await.reply(),
            CommandReply::Rejected
        );
        assert_eq!(
            runtime.approve_session_tool(command(&notice)).await.reply(),
            CommandReply::Rejected
        );
        assert_eq!(other.executed.load(Ordering::SeqCst), 0);
        assert_eq!(
            runtime.approve(command(&notice)).await.reply(),
            CommandReply::Accepted
        );
        collect_until_finished(&mut streams.data, &mut streams.control).await;
        let reply = runtime.submit(submit_cmd("run-tool-second")).await;
        let reply = if session_grant {
            let (events, finished) =
                collect_until_finished(&mut streams.data, &mut streams.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
            assert!(
                !events
                    .control
                    .iter()
                    .any(|event| { matches!(event.payload(), EventPayload::ApprovalRequired(_)) })
            );
            let mut other = submit_cmd("run-tool-other-session");
            other.session = SessionId::new("sess-other").unwrap();
            runtime.submit(other).await
        } else {
            reply
        };
        let notice = next_notice(&mut streams.control).await;
        assert!(notice.run_tool);
        assert_eq!(
            first.executed.load(Ordering::SeqCst),
            if session_grant { 3 } else { 2 }
        );
        runtime
            .approve(ApproveCommand {
                request: RequestId::new("run-tool-second-decision").unwrap(),
                run: reply.run().unwrap().clone(),
                call: notice.call,
                approval: notice.approval,
            })
            .await;
        collect_until_finished(&mut streams.data, &mut streams.control).await;
        if session_grant {
            let scoped = runtime.clone().with_authority(|| true);
            let reply = scoped.submit(submit_cmd("scoped-run-tool")).await;
            assert_eq!(reply.reply(), CommandReply::Accepted);
            let (events, finished) =
                collect_until_finished(&mut streams.data, &mut streams.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
            assert_eq!(
                tool_finished_map(&events).values().next().unwrap().status(),
                ExecutionStatus::Denied
            );
            assert!(
                !events
                    .control
                    .iter()
                    .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
            );
            assert_eq!(first.executed.load(Ordering::SeqCst), 4);
        }
    });
}

struct RevocableTestTool {
    revoked: AtomicBool,
}

impl ToolPort for RevocableTestTool {
    fn describe(&self) -> ToolSpec {
        ToolSpec::new(
            ToolId::new("plugin_test_command", nxa_core::M0_REVISION).unwrap(),
            "test command",
            r#"{"type":"object"}"#,
        )
        .unwrap()
    }

    fn approval_preview(&self, call: &ToolCall) -> Result<Option<String>, AgentError> {
        if call.args().as_str() == "{}" {
            Ok(Some(r#"["/bin/true"]"#.to_owned()))
        } else {
            Err(runtime_error(
                ErrorCategory::InvalidInput,
                "invalid invocation",
            ))
        }
    }

    fn availability(&self) -> ToolAvailability {
        if self.revoked.load(Ordering::Acquire) {
            ToolAvailability::Revoked
        } else {
            ToolAvailability::Revocable
        }
    }

    fn execute(&self, _: &ToolCall, _: &ToolContext) -> ToolOutcome {
        panic!("a refused invocation must not execute")
    }
}
