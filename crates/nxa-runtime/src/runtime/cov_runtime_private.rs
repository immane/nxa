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
use nxa_core::ProviderCapabilities;
use nxa_core::commands::MAX_TEXT_FRAGMENT_BYTES;

/// Minimal provider only used to build a real `Shared` with its bounded
/// channels; the covered helpers never invoke it.
struct NoopProvider;

struct GatedExplorationProvider {
    name: &'static str,
    started: mpsc::UnboundedSender<&'static str>,
    release: StdMutex<std::sync::mpsc::Receiver<()>>,
}

impl ProviderPort for GatedExplorationProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        NoopProvider.capabilities()
    }

    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        self.stream_with_sink(request, context, &|_| {})
    }

    fn supports_incremental_streaming(&self) -> bool {
        true
    }

    fn stream_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        assert!(request.enabled_tools().is_empty());
        assert_eq!(request.conversation().len(), 1);
        let text = ProviderEvent::TextDelta {
            item_key: "answer".into(),
            text: self.name.into(),
        };
        sink(text.clone());
        self.started.send(self.name).unwrap();
        let _ = self
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5));
        if let Err(error) = context.check_active() {
            return vec![ProviderEvent::Failed(error)];
        }
        vec![
            text,
            ProviderEvent::TurnFinished(
                nxa_core::TurnFinished::try_new(
                    nxa_core::FinishReason::Stop,
                    Usage::new(None, None, nxa_core::UsageFinality::Final),
                    None,
                )
                .unwrap(),
            ),
        ]
    }
}

impl ProviderPort for NoopProvider {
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
        Vec::new()
    }
}

pub(super) fn shared_with_data() -> (Arc<Shared>, mpsc::Receiver<RunEvent>) {
    let (runtime, streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    (runtime.shared, streams.data)
}

pub(super) fn shared_with_control() -> (Arc<Shared>, mpsc::Receiver<RunEvent>) {
    let (runtime, streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    (runtime.shared, streams.control)
}

fn active_for(run: &RunId) -> ActiveRun {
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
        session: SessionId::new("sess-cov-private").expect("valid session id"),
        request: RequestId::new("req-cov-private").expect("valid request id"),
        profile: "cov-profile".to_owned(),
        read_only: false,
        allow_helper_edits: false,
        child_follow_up: false,
        command_follow_up: false,
        started: StdInstant::now(),
        deadline: StdInstant::now() + Duration::from_secs(60),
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

pub(super) fn context_exchange(
    run: &RunId,
    n: usize,
    output_bytes: usize,
) -> Vec<ModelContextItem> {
    let call = ToolCall::new(
        run.clone(),
        TurnId::new(format!("turn-{n}")).expect("valid turn"),
        CallId::new(format!("call-{n}")).expect("valid call"),
        ToolId::new("host_read", nxa_core::M0_REVISION).expect("valid tool"),
        nxa_core::NormalizedArgs::new("{}").expect("valid args"),
    );
    let item = format!("item-{n}");
    let reference = format!("reference-{n}");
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
                "x".repeat(output_bytes),
                false,
            )
            .expect("bounded outcome"),
        )
        .expect("result item"),
    ]
}

pub(super) fn context_run() -> ActiveRun {
    let mut active = active_for(&RunId::new("run-context").expect("valid run"));
    active
        .conversation
        .push(ModelContextItem::user_text("current task").expect("user"));
    active
}

fn uncertain_context_exchange(run: &RunId, n: usize) -> Vec<ModelContextItem> {
    let mut items = context_exchange(run, n, 20_000);
    let ModelContextItem::ToolResult { outcome, .. } = &mut items[1] else {
        unreachable!();
    };
    *outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::Unknown,
        Evidence::HostObserved,
        "x".repeat(20_000),
        false,
    )
    .unwrap();
    items
}

fn check_terminal_slot(live: bool) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let (runtime, _streams) = Runtime::new(
            RuntimeConfig {
                limits: Limits::m0_test(),
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            Arc::new(NoopProvider),
            Vec::new(),
        );
        let runtime = runtime.with_authority(move || live);
        let mut active = context_run();
        active.authority = runtime.authority.clone();
        let run = active.run.clone();
        let call = ToolCall::new(
            run.clone(),
            TurnId::new("turn-terminal-slot").expect("turn"),
            CallId::new("call-terminal-slot").expect("call"),
            ToolId::new("host_read", nxa_core::M0_REVISION).expect("tool"),
            nxa_core::NormalizedArgs::new("{}").expect("args"),
        );
        active.conversation.push(
            ModelContextItem::assistant_call(
                "item-terminal-slot",
                "provider-terminal-slot",
                call.clone(),
            )
            .expect("call item"),
        );
        active.current = Some(CurrentCall {
            call: call.clone(),
            item_key: "item-terminal-slot".to_owned(),
            provider_ref: "provider-terminal-slot".to_owned(),
            binding: None,
            dispatched: true,
        });
        active.outcome_slot = Some((
            call.call().clone(),
            ToolOutcome::new(
                ExecutionStatus::TimedOut,
                EffectState::Unknown,
                Evidence::Uncertain,
                "tool termination is unconfirmed",
                false,
            )
            .expect("outcome"),
        ));
        runtime.shared.state.lock().await.active = Some(active);

        runtime.finish_run(&run, RunOutcome::Failed, None).await;
        let state = runtime.shared.state.lock().await;
        let retained = &state
            .history
            .back()
            .expect("uncertain exchange retained")
            .items;
        assert!(retained.iter().any(|item| matches!(
            item,
            ModelContextItem::ToolResult { call: retained_call, outcome, .. }
                if retained_call == call.call()
                    && outcome.effect() == EffectState::Unknown
                    && outcome.content() == if live {
                        "tool termination is unconfirmed"
                    } else {
                        "tool result withheld after revocation"
                    }
        )));
        assert!(!state.history_safety_exhausted);
        assert!(context_calls_are_paired(retained));
    });
}

fn fragment(turn: &str, item_key: &str, text: &str) -> AssistantText {
    AssistantText::new(TurnId::new(turn).expect("valid turn id"), item_key, text)
        .expect("valid text fragment")
}

fn drain(data: &mut mpsc::Receiver<RunEvent>) -> Vec<RunEvent> {
    let mut events = Vec::new();
    while let Ok(event) = data.try_recv() {
        events.push(event);
    }
    events
}

fn assert_delta(event: &RunEvent, turn: &str, item_key: &str, text: &str, seq: EventSequence) {
    assert_eq!(event.seq(), seq);
    match event.payload() {
        EventPayload::AssistantTextDelta(fragment) => {
            assert_eq!(fragment.turn.as_str(), turn);
            assert_eq!(fragment.item_key, item_key);
            assert_eq!(fragment.text, text);
        }
        other => panic!("expected an assistant text delta, got {other:?}"),
    }
}
