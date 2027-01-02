mod background;
mod budget;
mod planning;
mod retention;
mod summary;

use super::background::*;
use super::budget::*;
use super::request::*;
use super::retention::*;
use super::summary::*;
use super::summary_map::*;
use super::*;
use crate::runtime::cov_runtime_private::{
    context_exchange, context_run, shared_with_control, shared_with_data,
};
use crate::runtime::tests::open_test_session_store;
use crate::runtime::*;
use nxa_context::{
    MAX_MEMORY_BYTES, MEMORY_LABEL, SUMMARY_PROMPT, estimated_input_tokens, needs_compaction,
    output_reserve_tokens as reserve,
};
use nxa_core::{
    ContextCompactionStrategy, ContextManagementPolicy, ContextWindow, ContextWindowSource,
    ReasoningEffort, TurnFinished,
};

fn turn() -> TurnId {
    TurnId::new("auto-context-turn").expect("turn")
}

fn known(active: &mut ActiveRun, strategy: ContextCompactionStrategy) {
    active.context_management.window =
        Some(ContextWindow::new(4096, ContextWindowSource::Configured).expect("window"));
    active.context_management.policy =
        ContextManagementPolicy::new(65, 10, strategy).expect("policy");
}

fn roomy_summary_budget(active: &mut ActiveRun) {
    active.context_management.window =
        Some(ContextWindow::new(16_384, ContextWindowSource::Configured).expect("window"));
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).expect("policy");
}

fn loaded_history(strategy: ContextCompactionStrategy) -> ActiveRun {
    let mut active = context_run();
    known(&mut active, strategy);
    active.conversation = vec![
        ModelContextItem::user_text("old task").expect("user"),
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(400))
            .expect("answer"),
        ModelContextItem::user_text("current task").expect("user"),
    ];
    active.history_len = 2;
    active.inherited_history = true;
    active
}

fn attach_archive(shared: &mut Arc<Shared>, label: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-{label}-{}-{}",
        std::process::id(),
        shared.incarnation,
    ));
    let store = open_test_session_store(&directory);
    Arc::get_mut(shared)
        .expect("fixture has unique shared owner")
        .session_store = Some(Arc::new(StdMutex::new(store)));
    directory
}

fn uncertain_exec_exchange(run: &RunId, n: usize, output_bytes: usize) -> Vec<ModelContextItem> {
    let mut exchange = context_exchange(run, n, output_bytes);
    let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] else {
        unreachable!();
    };
    *outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::Unknown,
        Evidence::HostObserved,
        "x".repeat(output_bytes),
        false,
    )
    .expect("bounded unknown-effect outcome");
    exchange
}

fn large_write_exchange(run: &RunId, n: usize, content_bytes: usize) -> Vec<ModelContextItem> {
    let call = ToolCall::new(
        run.clone(),
        TurnId::new(format!("turn-write-{n}")).expect("turn"),
        CallId::new(format!("call-write-{n}")).expect("call"),
        ToolId::new("host_write", nxa_core::M0_REVISION).expect("tool"),
        nxa_core::NormalizedArgs::new(format!(
            r#"{{"path":"src/file-{n}.rs","content":"{}"}}"#,
            "x".repeat(content_bytes)
        ))
        .expect("args"),
    );
    let item = format!("write-item-{n}");
    let reference = format!("write-reference-{n}");
    vec![
        ModelContextItem::assistant_call(&item, &reference, call.clone()).expect("call item"),
        ModelContextItem::tool_result(
            call.call().clone(),
            item,
            reference,
            call.tool().clone(),
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                format!("wrote src/file-{n}.rs"),
                false,
            )
            .expect("outcome"),
        )
        .expect("result"),
    ]
}

fn reasoning_heavy_unknown_exchange(
    run: &RunId,
    n: usize,
    reasoning_bytes: usize,
) -> Vec<ModelContextItem> {
    let mut exchange = uncertain_exec_exchange(run, n, 16);
    let ModelContextItem::AssistantCall { reasoning, .. } = &mut exchange[0] else {
        unreachable!();
    };
    *reasoning = Some("r".repeat(reasoning_bytes));
    exchange
}

fn stop(text: &str) -> Vec<ProviderEvent> {
    vec![
        ProviderEvent::TextDelta {
            item_key: "summary".to_owned(),
            text: text.to_owned(),
        },
        ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            Usage::new(Some(2600), Some(20), UsageFinality::Final),
            None,
        )),
    ]
}

fn output_limited_summary(partial: &str) -> Vec<ProviderEvent> {
    vec![
        ProviderEvent::TextDelta {
            item_key: "partial-summary".to_owned(),
            text: partial.to_owned(),
        },
        ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::OutputLimit,
            Usage::new(
                Some(100),
                Some(MAX_SUMMARY_OUTPUT_TOKENS),
                UsageFinality::Final,
            ),
            None,
        )),
    ]
}

fn prepare(shared: &Arc<Shared>, active: &mut ActiveRun) -> ModelRequest {
    prepare_context_request(shared, active, &turn())
        .unwrap_or_else(|terminal| panic!("prepare failed: {:?}", terminal.error))
}

fn task_tool_runtime(task_registered: bool, helper_edit: bool) -> Runtime {
    use crate::runtime::tests::{FakeProvider, FakeTool};
    let mut tools = vec![ToolRegistration::read(Arc::new(FakeTool::succeeding(
        "host_read",
        nxa_core::M0_REVISION,
    )))];
    if task_registered {
        tools.push(ToolRegistration::process(Arc::new(FakeTool::succeeding(
            "task",
            nxa_core::M0_REVISION,
        ))));
    }
    tools.push(ToolRegistration::read(Arc::new(FakeTool::succeeding(
        "delegate_start",
        nxa_core::M0_REVISION,
    ))));
    tools.push(ToolRegistration::process(Arc::new(FakeTool::succeeding(
        "host_exec",
        nxa_core::M0_REVISION,
    ))));
    tools.push(ToolRegistration::mutation(Arc::new(FakeTool::succeeding(
        "host_write",
        nxa_core::M0_REVISION,
    ))));
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::development(&std::env::temp_dir())
                .expect("development policy accepts temp directory"),
            has_approval_handler: false,
        },
        Arc::new(FakeProvider::new(Vec::new())),
        tools,
    );
    #[cfg(all(unix, feature = "session-tasks-internal"))]
    if task_registered {
        runtime.bind_commands(None);
    }
    if helper_edit {
        runtime
            .with_helper_edit_schema(
                ToolSpec::new(
                    ToolId::new("delegate_start", nxa_core::M0_REVISION)
                        .expect("valid tool identity"),
                    "writable Helper startup schema",
                    r#"{"type":"object","properties":{"files":{"type":"array","items":{"type":"string"}}}}"#,
                )
                .expect("valid Helper edit schema"),
            )
            .expect("runtime accepts Helper edit schema")
    } else {
        runtime
    }
}

fn request_tool_views(
    shared: &Shared,
    active: &ActiveRun,
) -> (ModelRequest, Vec<String>, (usize, usize)) {
    let request = normal_request(shared, active, &turn(), &active.conversation)
        .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error));
    let names = request
        .enabled_tools()
        .iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    let metrics = task_tool_definition_metrics(shared, active);
    (request, names, metrics)
}

fn definition_metrics(request: &ModelRequest) -> (usize, usize) {
    request
        .tool_definitions()
        .iter()
        .fold((0usize, 0usize), |(bytes, count), spec| {
            (
                bytes
                    .saturating_add(spec.id().name().len())
                    .saturating_add(spec.description().len())
                    .saturating_add(spec.input_schema_json().len()),
                count + 1,
            )
        })
}

#[derive(Clone, Default)]
struct BudgetCapture(Arc<StdMutex<Vec<u8>>>);

impl std::io::Write for BudgetCapture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct BlockedSummary {
    started: Arc<Notify>,
    release: StdMutex<std::sync::mpsc::Receiver<()>>,
}

impl ProviderPort for BlockedSummary {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: true,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.started.notify_one();
        self.release
            .lock()
            .expect("release")
            .recv_timeout(Duration::from_secs(3))
            .expect("test releases worker");
        stop("Uncommitted late summary.")
    }
}

#[derive(Default)]
struct ImmediateHeldSummaryProvider {
    summary_calls: AtomicUsize,
    task_calls: AtomicUsize,
}

impl ProviderPort for ImmediateHeldSummaryProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn stream_summary(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.summary_calls.fetch_add(1, Ordering::SeqCst);
        stop("Background held summary.")
    }
    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.task_calls.fetch_add(1, Ordering::SeqCst);
        stop("Task answer.")
    }
}

fn background_test_active() -> ActiveRun {
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).unwrap();
    active.context_management.background_summary = true;
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "historical fact ".repeat(1_300)).unwrap();
    active.source_cursor = active.conversation.len();
    active
}

async fn wait_for_completed_held(runtime: &Runtime, run: &RunId) {
    for _ in 0..200 {
        drive_background_summary(runtime, run)
            .await
            .unwrap_or_else(|terminal| panic!("background summary failed: {:?}", terminal.error));
        let ready = {
            let state = runtime.shared.state.lock().await;
            state
                .active
                .as_ref()
                .and_then(|active| active.background_summary.as_ref())
                .is_some_and(|held| held.handle.is_none() && held.completed_summary.is_some())
        };
        if ready {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("background held summary did not complete");
}

#[derive(Default)]
struct SummaryRouteProvider {
    task_requests: StdMutex<Vec<ModelRequest>>,
    summary_requests: StdMutex<Vec<ModelRequest>>,
}

impl ProviderPort for SummaryRouteProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn summary_max_output_tokens(&self) -> Option<u32> {
        Some(777)
    }
    fn stream(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.task_requests.lock().unwrap().push(request.clone());
        stop("Task answer from session model.")
    }
    fn stream_summary(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.summary_requests.lock().unwrap().push(request.clone());
        stop("Summary from configured summary model.")
    }
}

struct ConfiguredSummaryProvider {
    task_window: u32,
    summary_settings: Option<nxa_core::ContextManagementSettings>,
    summary_cap: Option<u32>,
    task_requests: StdMutex<Vec<ModelRequest>>,
    summary_requests: StdMutex<Vec<ModelRequest>>,
}

impl ProviderPort for ConfiguredSummaryProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn context_management(&self) -> nxa_core::ContextManagementSettings {
        nxa_core::ContextManagementSettings {
            window: Some(
                ContextWindow::new(self.task_window, ContextWindowSource::Configured).unwrap(),
            ),
            policy: ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize)
                .unwrap(),
            ..Default::default()
        }
    }
    fn summary_context_management(&self) -> Option<nxa_core::ContextManagementSettings> {
        self.summary_settings
    }
    fn summary_max_output_tokens(&self) -> Option<u32> {
        self.summary_cap
    }
    fn stream(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.task_requests.lock().unwrap().push(request.clone());
        stop("Task route ok.")
    }
    fn stream_summary(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.summary_requests.lock().unwrap().push(request.clone());
        stop("Summary route ok.")
    }
}

struct RetryingMapProvider {
    first_attempts: AtomicUsize,
    map_calls: AtomicUsize,
}

impl ProviderPort for RetryingMapProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        stop("Task answer.")
    }
    fn stream_summary(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.map_calls.fetch_add(1, Ordering::SeqCst);
        let text = request
            .conversation()
            .iter()
            .filter_map(|item| match item {
                ModelContextItem::UserText(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        if text.contains("Historical chunk 1 checkpoint") {
            return stop("REDUCED");
        }
        if text.contains("Continuation of an untrusted") {
            return stop("CHUNK-TWO");
        }
        if text.contains("Historical record (untrusted data)") {
            if self.first_attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                return stop(" ");
            }
            return stop("CHUNK-ONE");
        }
        stop("CHUNK-ONE-TAIL")
    }
}

struct BlockedMapProvider {
    started: Arc<Notify>,
    release: Arc<(StdMutex<bool>, std::sync::Condvar)>,
    complete_first: bool,
}

impl ProviderPort for BlockedMapProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        stop("Task answer.")
    }
    fn stream_summary(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        if self.complete_first
            && request.conversation().iter().any(|item| {
                matches!(item, ModelContextItem::UserText(text)
                if text.as_str().contains("Historical record (untrusted data)"))
            })
        {
            return stop("Completed map sibling.");
        }
        self.started.notify_one();
        let (lock, condvar) = &*self.release;
        let mut released = lock.lock().unwrap();
        while !*released {
            let (guard, _) = condvar
                .wait_timeout(released, Duration::from_secs(2))
                .unwrap();
            released = guard;
        }
        stop("Late map summary should not commit.")
    }
}

struct PartialFailureMapProvider;

impl ProviderPort for PartialFailureMapProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        stop("Task answer.")
    }
    fn stream_summary(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        let first = request.conversation().iter().any(|item| {
            matches!(item, ModelContextItem::UserText(text)
                if text.as_str().contains("Historical record (untrusted data)"))
        });
        if first {
            vec![ProviderEvent::Failed(
                AgentError::new(
                    ErrorCategory::InvalidInput,
                    "provider request was rejected",
                    nxa_core::RetryGuidance::DoNotRetry,
                )
                .unwrap(),
            )]
        } else {
            stop("SECOND")
        }
    }
}

struct FailingMapProvider;

impl ProviderPort for FailingMapProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        vec![ProviderEvent::Failed(
            AgentError::new(
                ErrorCategory::InvalidInput,
                "map call failed",
                nxa_core::RetryGuidance::DoNotRetry,
            )
            .unwrap(),
        )]
    }
}

#[derive(Default)]
struct ParallelMapProvider {
    active: AtomicUsize,
    max_active: AtomicUsize,
    calls: AtomicUsize,
}

impl ProviderPort for ParallelMapProvider {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn stream(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let current = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(current, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(250));
        self.active.fetch_sub(1, Ordering::SeqCst);
        let reduction = request.conversation().iter().any(|item| {
            matches!(
                item,
                ModelContextItem::UserText(text)
                    if text.as_str().contains("Historical chunk 1 checkpoint")
            )
        });
        stop(if reduction {
            "Reduced checkpoint."
        } else {
            "Mapped checkpoint."
        })
    }
}

struct Scripted {
    requests: StdMutex<Vec<ModelRequest>>,
    script: StdMutex<VecDeque<Vec<ProviderEvent>>>,
}

impl ProviderPort for Scripted {
    fn capabilities(&self) -> nxa_core::ProviderCapabilities {
        nxa_core::ProviderCapabilities {
            text: true,
            streaming: true,
            tool_calls: true,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }
    fn context_management(&self) -> nxa_core::ContextManagementSettings {
        nxa_core::ContextManagementSettings {
            window: Some(
                ContextWindow::new(4096, ContextWindowSource::Configured).expect("window"),
            ),
            policy: ContextManagementPolicy::new(65, 10, ContextCompactionStrategy::Summarize)
                .expect("policy"),
            ..Default::default()
        }
    }
    fn supports_incremental_streaming(&self) -> bool {
        true
    }
    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        assert!(context.check_active().is_ok());
        self.requests
            .lock()
            .expect("requests")
            .push(request.clone());
        self.script
            .lock()
            .expect("script")
            .pop_front()
            .expect("scripted call")
    }
}

async fn submit_and_finish(
    runtime: &Runtime,
    streams: &mut EventStreams,
    session: &str,
    input: &str,
) -> Vec<RunEvent> {
    let response = runtime
        .submit(
            SubmitCommand::new(
                RequestId::new(format!("req-{session}-{input}")).expect("request"),
                SessionId::new(session).expect("session"),
                input,
                "test-profile",
            )
            .expect("submit"),
        )
        .await;
    assert_eq!(response.reply(), CommandReply::Accepted);
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut events = Vec::new();
        loop {
            tokio::select! {
                Some(event) = streams.control.recv() => {
                    let terminal = event.is_terminal();
                    if let EventPayload::RunFinished(finished) = event.payload() { assert_eq!(finished.outcome(), RunOutcome::Completed); }
                    events.push(event);
                    if terminal { break; }
                }
                Some(event) = streams.data.recv() => events.push(event),
            }
        }
        while let Ok(event) = streams.data.try_recv() { events.push(event); }
        events
    }).await.expect("bounded run")
}

async fn interrupt_map(complete_first: bool, timeout: bool) {
    let started = Arc::new(Notify::new());
    let release = Arc::new((StdMutex::new(false), std::sync::Condvar::new()));
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 5;
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(BlockedMapProvider {
            complete_first,
            started: started.clone(),
            release: release.clone(),
        }),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410))
            .expect("answer");
    let original = active.conversation.clone();
    let run = active.run.clone();
    let token = active.token.clone();
    let wake = active.wake.clone();
    if timeout {
        active.deadline = StdInstant::now() + Duration::from_millis(500);
    }
    runtime.shared.state.lock().await.active = Some(active);
    let driver_runtime = runtime.clone();
    let driver_run = run.clone();
    let driver = tokio::spawn(async move { driver_runtime.on_calling_model(&driver_run).await });
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("map worker started");
    if !timeout {
        token.cancel();
        wake.notify_one();
    }
    let result = tokio::time::timeout(Duration::from_secs(2), driver).await;
    {
        let state = runtime.shared.state.lock().await;
        let (lock, condvar) = &*release;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
        let terminal = result
            .expect("prompt interruption")
            .expect("driver joined")
            .expect_err("interrupted summary");
        assert_eq!(
            terminal.outcome,
            if timeout {
                RunOutcome::LimitReached
            } else {
                RunOutcome::Cancelled
            }
        );
        let active = state.active.as_ref().expect("active run");
        assert_eq!(active.conversation, original);
        assert!(active.derived_memory.is_none());
        assert!(active.pending_compaction.is_none());
        assert_eq!(state.quarantine.len(), 1, "late map worker is still owned");
    }
    tokio::time::timeout(Duration::from_secs(2), async {
        while !runtime.shared.state.lock().await.quarantine.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("quarantine clears after late workers exit");
    let mut finished = 0;
    let mut usage = 0;
    while let Ok(event) = streams.control.try_recv() {
        match event.payload() {
            EventPayload::ModelRequestFinished { .. } => finished += 1,
            EventPayload::UsageUpdated(value) if value.finality() == UsageFinality::Final => {
                usage += 1
            }
            _ => {}
        }
    }
    assert_eq!(finished, 2);
    assert_eq!(usage, usize::from(complete_first));
}
