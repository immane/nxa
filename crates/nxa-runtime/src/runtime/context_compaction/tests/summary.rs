use super::*;

#[test]
fn historical_reasoning_replay_policy_controls_counting_and_request_projection() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(131_072, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(80, 10, ContextCompactionStrategy::Summarize).unwrap();
    for n in 0..4 {
        let mut group = context_exchange(&active.run, n, 32);
        if let ModelContextItem::AssistantCall { reasoning, .. } = &mut group[0] {
            *reasoning = Some(format!("reasoning trace {n} ").repeat(4_000));
        }
        active.conversation.extend(group);
    }
    let original = active.conversation.clone();
    active.reasoning_replay_policy = nxa_core::ReasoningReplayPolicy::Required;
    let required_request = normal_request(&shared, &active, &turn(), &original)
        .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error));
    let required_estimate = estimate(&active, &required_request);
    assert!(
        required_request
            .conversation()
            .iter()
            .all(|item| item.reasoning().is_none() || item.reasoning().is_some()),
        "required reasoning remains in request"
    );
    assert_eq!(
        required_request
            .conversation()
            .iter()
            .filter(|item| item.reasoning().is_some())
            .count(),
        4
    );
    active.reasoning_replay_policy = nxa_core::ReasoningReplayPolicy::RecentTurns { turns: 1 };

    let request = prepare(&shared, &mut active);

    assert_eq!(
        active.conversation, original,
        "source reasoning is not mutated"
    );
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 0);
    assert!(
        required_estimate > estimate(&active, &request),
        "old reasoning was counted/replayed when required and omitted otherwise"
    );
    assert_eq!(
        request
            .conversation()
            .iter()
            .filter(|item| item.reasoning().is_some())
            .count(),
        1,
        "only the recent assistant group keeps reasoning"
    );
    assert!(request.conversation().iter().any(|item| {
        item.reasoning()
            .is_some_and(|trace| trace.starts_with("reasoning trace 3"))
    }));
}
#[test]
fn task_output_override_does_not_increase_summary_output_or_inherit_recovery_note() {
    let (mut shared, _data) = shared_with_data();
    Arc::get_mut(&mut shared)
        .expect("fixture has unique shared owner")
        .limits
        .max_model_turns_per_run = 100;
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(94_208, ContextWindowSource::Configured).unwrap());
    active.context_management.max_output_tokens = Some(32_768);
    active.output_limit_recovery_used = true;
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(8_000))
            .unwrap();
    let request = prepare(&shared, &mut active);
    assert!(active.pending_compaction.is_some());
    assert_eq!(request.max_output_tokens(), Some(4096));
    assert!(!request.context_note().contains("discarded as incomplete"));
}
#[test]
fn summary_uses_isolated_instructions_and_ends_with_the_summary_operation() {
    let (mut shared, _data) = shared_with_data();
    Arc::get_mut(&mut shared)
        .expect("unique shared state")
        .instructions =
        ModelInstructions::new("Continue coding until the issue is solved.", "Run tests.")
            .expect("instructions");
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    let original = active.conversation.clone();
    active.derived_memory = Some("Earlier verified finding.".to_owned());

    let request = prepare(&shared, &mut active);

    assert_eq!(request.instructions().agent(), SUMMARY_PROMPT);
    for heading in [
        "Objective",
        "Constraints",
        "Decisions",
        "Progress",
        "Files/Symbols",
        "Tests/Evidence",
        "Open questions",
        "Next steps",
    ] {
        assert!(SUMMARY_PROMPT.contains(heading));
    }
    assert!(request.instructions().environment().is_empty());
    assert!(
        matches!(request.conversation().last(), Some(ModelContextItem::UserText(text))
        if text.as_str() == SUMMARY_REQUEST)
    );
    assert!(request.conversation().iter().any(|item| matches!(item,
        ModelContextItem::UserText(text) if text.as_str().contains("current task"))));
    assert!(request.conversation().iter().any(|item| matches!(item,
        ModelContextItem::AssistantText { text, .. }
            if text.as_str().contains("Earlier verified finding."))));
    assert!(request.tool_definitions().is_empty());
    assert_eq!(active.conversation, original);

    let normal = normal_request(&shared, &active, &turn(), &active.conversation)
        .unwrap_or_else(|_| panic!("normal request"));
    assert_eq!(normal.instructions(), &shared.instructions);
}
#[test]
fn roomy_summary_request_gets_more_than_the_old_2048_token_ceiling() {
    let (mut shared, _data) = shared_with_data();
    Arc::get_mut(&mut shared)
        .expect("fixture has unique shared owner")
        .limits
        .max_model_turns_per_run = 100;
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(94_208, ContextWindowSource::Configured).expect("window"));
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(8_000))
            .expect("answer");

    let request = prepare(&shared, &mut active);

    assert_eq!(request.max_output_tokens(), Some(4096));
    assert!(active.pending_compaction.is_some());
    assert!(estimate(&active, &request) + 4096 <= 94_208);
}
#[test]
fn summary_and_task_calibration_are_isolated_for_observation_and_requests() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    prepare(&shared, &mut active);
    let run = active.run.clone();
    let initial_task_scale = active.token_estimator.scale_millis();
    let raw = active.input_estimate;
    ingest_summary(
        &shared,
        &mut active,
        &run,
        vec![ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            Usage::new(Some(raw * 2), Some(219), UsageFinality::Final),
            None,
        ))],
        &mut StreamedPrefix::default(),
    )
    .unwrap_or_else(|terminal| panic!("empty summary retry failed: {:?}", terminal.error));
    assert!(active.summary_token_estimator.scale_millis() > initial_task_scale);
    assert_eq!(active.token_estimator.scale_millis(), initial_task_scale);
    let retry = prepare(&shared, &mut active);
    assert_eq!(active.input_estimate, estimated_input_tokens(&retry));
    assert!(active.summary_token_estimator.estimate(&retry) > estimate(&active, &retry));
    assert!(
        active.summary_token_estimator.estimate(&retry)
            + u64::from(retry.max_output_tokens().unwrap())
            <= 16_384
    );

    let summary_scale = active.summary_token_estimator.scale_millis();
    active.input_estimate = 100;
    calibrate_estimate(
        &mut active,
        &[ProviderEvent::Usage(Usage::new(
            Some(300),
            Some(10),
            UsageFinality::Final,
        ))],
    );
    assert!(active.token_estimator.scale_millis() > initial_task_scale);
    assert_eq!(active.summary_token_estimator.scale_millis(), summary_scale);
}
#[test]
fn empty_or_reasoning_only_summary_retries_once_then_stops() {
    for events in [
        stop("   "),
        vec![
            ProviderEvent::ReasoningDelta {
                text: "Private reasoning is not a summary.".to_owned(),
            },
            ProviderEvent::TurnFinished(TurnFinished::new(
                FinishReason::Stop,
                Usage::new(Some(100), Some(219), UsageFinality::Final),
                None,
            )),
        ],
    ] {
        let (shared, _data) = shared_with_data();
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        roomy_summary_budget(&mut active);
        let original = active.conversation.clone();
        active.derived_memory = Some("Prior accepted memory.".to_owned());
        let first = prepare(&shared, &mut active);
        let run = active.run.clone();
        assert_eq!(
            ingest_summary(
                &shared,
                &mut active,
                &run,
                events.clone(),
                &mut StreamedPrefix::default(),
            )
            .unwrap_or_else(|terminal| panic!("empty retry failed: {:?}", terminal.error)),
            RunState::CallingModel
        );
        assert_eq!(active.conversation, original);
        assert_eq!(
            active.derived_memory.as_deref(),
            Some("Prior accepted memory.")
        );
        let retry = prepare(&shared, &mut active);
        assert_eq!(first.conversation(), retry.conversation());
        assert_eq!(active.turns_used, 2);
        let terminal = ingest_summary(
            &shared,
            &mut active,
            &run,
            events,
            &mut StreamedPrefix::default(),
        )
        .expect_err("a second empty response must stop");
        assert_eq!(terminal.outcome, RunOutcome::Failed);
        assert_eq!(active.turns_used, 2);
        assert!(active.pending_compaction.is_none());
        assert_eq!(active.conversation, original);
        assert_eq!(
            active.derived_memory.as_deref(),
            Some("Prior accepted memory.")
        );
    }
}
#[test]
fn provider_usage_telemetry_merges_split_final_counters() {
    let (shared, _data) = shared_with_data();
    let capture = BudgetCapture::default();
    *shared.diagnostic_writer.lock().unwrap() = Some(Box::new(capture.clone()));
    let run = RunId::new("telemetry-merge-run").unwrap();
    let turn = TurnId::new("telemetry-merge-turn").unwrap();
    let events = vec![
        ProviderEvent::Usage(
            Usage::new(Some(120), None, UsageFinality::Final).with_cache(Some(40), None),
        ),
        ProviderEvent::TextDelta {
            item_key: "answer".into(),
            text: "text".into(),
        },
        ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            Usage::new(None, Some(30), UsageFinality::Final),
            None,
        )),
    ];
    record_provider_usage_telemetry(
        &shared,
        &run,
        &turn,
        nxa_core::ModelRequestPurpose::Task,
        Some(100),
        1_000,
        &events,
    );
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("purpose=Task input_tokens=120 output_tokens=30 cache_read_input_tokens=40"),
        "{log}"
    );
}
#[test]
fn summary_overflow_splits_once_and_fails_closed_on_repeated_overflow() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.derived_memory = Some("Previous accepted memory.".into());
    let original = active.conversation.clone();
    prepare(&shared, &mut active);
    let initial_chunks = active
        .pending_compaction
        .as_ref()
        .expect("summary staged")
        .summary_chunks
        .len();
    let run = active.run.clone();
    let overflow = vec![ProviderEvent::Failed(
        AgentError::new(
            ErrorCategory::InvalidInput,
            "provider request was too long",
            nxa_core::RetryGuidance::DoNotRetry,
        )
        .unwrap(),
    )];
    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            overflow.clone(),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("overflow retry failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    assert_eq!(active.conversation, original);
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Previous accepted memory.")
    );
    let stage = active.pending_compaction.as_ref().unwrap();
    assert!(stage.overflow_retry_used);
    assert_eq!(stage.summary_chunks.len(), initial_chunks + 1);
    assert_eq!(stage.summary_index, 0);
    let _request = prepare(&shared, &mut active);
    let terminal = ingest_summary(
        &shared,
        &mut active,
        &run,
        overflow,
        &mut StreamedPrefix::default(),
    )
    .expect_err("second overflow must not retry again");
    assert_eq!(terminal.outcome, RunOutcome::Failed);
    assert_eq!(
        terminal.error.as_ref().map(AgentError::message),
        Some("provider request was too long")
    );
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.conversation, original);
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Previous accepted memory.")
    );
}
#[tokio::test]
async fn optional_native_compaction_hook_replaces_generic_summary_call() {
    #[derive(Default)]
    struct NativeProvider {
        native_calls: AtomicUsize,
        summary_calls: AtomicUsize,
        task_calls: AtomicUsize,
    }
    impl ProviderPort for NativeProvider {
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
        fn supports_native_compaction(&self) -> bool {
            true
        }
        fn native_compaction(
            &self,
            _: &ModelRequest,
            _: &ProviderContext,
        ) -> Option<Vec<ProviderEvent>> {
            self.native_calls.fetch_add(1, Ordering::SeqCst);
            Some(stop("Native compacted checkpoint."))
        }
        fn stream_summary(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
            self.summary_calls.fetch_add(1, Ordering::SeqCst);
            stop("Generic summary should not be used.")
        }
        fn stream(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
            self.task_calls.fetch_add(1, Ordering::SeqCst);
            stop(if request.instructions().agent() == SUMMARY_PROMPT {
                "Generic summary should not be used."
            } else {
                "Task answer."
            })
        }
    }
    let provider = Arc::new(NativeProvider::default());
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).unwrap();
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "historical fact ".repeat(2_200)).unwrap();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    let state = runtime
        .on_calling_model(&run)
        .await
        .unwrap_or_else(|terminal| panic!("native summary failed: {:?}", terminal.error));
    assert_eq!(state, RunState::CallingModel);
    assert_eq!(provider.native_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.summary_calls.load(Ordering::SeqCst), 0);
    assert_eq!(provider.task_calls.load(Ordering::SeqCst), 0);
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Native compacted checkpoint.")
    );
}
#[test]
fn empty_summary_retry_allowance_is_shared_across_chunks() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(32_768, ContextWindowSource::Configured).unwrap());
    active.conversation[1] =
        ModelContextItem::assistant_text("large-old-answer", "historical fact ".repeat(8_000))
            .unwrap();
    let original = active.conversation.clone();
    prepare(&shared, &mut active);
    assert!(
        active
            .pending_compaction
            .as_ref()
            .unwrap()
            .summary_chunks
            .len()
            > 1
    );
    let run = active.run.clone();
    ingest_summary(
        &shared,
        &mut active,
        &run,
        stop(" "),
        &mut StreamedPrefix::default(),
    )
    .unwrap_or_else(|terminal| panic!("retry failed: {:?}", terminal.error));
    prepare(&shared, &mut active);
    ingest_summary(
        &shared,
        &mut active,
        &run,
        stop("First chunk accepted but not committed."),
        &mut StreamedPrefix::default(),
    )
    .unwrap_or_else(|terminal| panic!("first chunk failed: {:?}", terminal.error));
    assert_eq!(active.pending_compaction.as_ref().unwrap().summary_index, 1);
    prepare(&shared, &mut active);
    let terminal = ingest_summary(
        &shared,
        &mut active,
        &run,
        stop(" "),
        &mut StreamedPrefix::default(),
    )
    .expect_err("no-progress retries must be shared across chunks");
    assert_eq!(terminal.outcome, RunOutcome::Failed);
    assert_eq!(active.conversation, original);
    assert!(
        active.derived_memory.is_none(),
        "never commit a partial rolling summary"
    );
}
#[test]
fn incomplete_summary_has_one_shared_no_progress_retry() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    prepare(&shared, &mut active);
    let run = active.run.clone();
    for attempt in 0..2 {
        let mut events = output_limited_summary("discard me");
        *events.last_mut().unwrap() = ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Incomplete,
            Usage::new(Some(100), Some(20), UsageFinality::Final),
            None,
        ));
        let result = ingest_summary(
            &shared,
            &mut active,
            &run,
            events,
            &mut StreamedPrefix::default(),
        );
        assert_eq!(active.conversation, original);
        if attempt == 0 {
            assert!(matches!(result, Ok(RunState::CallingModel)));
            prepare(&shared, &mut active);
        } else {
            let terminal = result.expect_err("second incomplete summary must stop");
            assert_eq!(terminal.outcome, RunOutcome::Failed);
            assert!(active.pending_compaction.is_none());
        }
    }
}
#[test]
fn empty_and_incomplete_summaries_share_one_no_progress_retry() {
    for empty_first in [true, false] {
        let (shared, _data) = shared_with_data();
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        roomy_summary_budget(&mut active);
        let original = active.conversation.clone();
        prepare(&shared, &mut active);
        let run = active.run.clone();
        let empty = || stop(" ");
        let incomplete = || {
            let mut events = output_limited_summary("unaccepted partial summary");
            *events.last_mut().expect("terminal event") =
                ProviderEvent::TurnFinished(TurnFinished::new(
                    FinishReason::Incomplete,
                    Usage::new(Some(100), Some(20), UsageFinality::Final),
                    None,
                ));
            events
        };
        let (first, second) = if empty_first {
            (empty(), incomplete())
        } else {
            (incomplete(), empty())
        };

        assert_eq!(
            ingest_summary(
                &shared,
                &mut active,
                &run,
                first,
                &mut StreamedPrefix::default(),
            )
            .unwrap_or_else(|terminal| panic!("first recovery failed: {:?}", terminal.error)),
            RunState::CallingModel
        );
        assert_eq!(active.conversation, original);
        assert_eq!(active.turns_used, 1);
        prepare(&shared, &mut active);

        let terminal = ingest_summary(
            &shared,
            &mut active,
            &run,
            second,
            &mut StreamedPrefix::default(),
        )
        .expect_err("switching failure kinds must not grant another retry");
        assert_eq!(terminal.outcome, RunOutcome::Failed);
        assert_eq!(terminal.error.unwrap().category(), ErrorCategory::Protocol);
        assert_eq!(active.turns_used, 2);
        assert!(active.pending_compaction.is_none());
        assert_eq!(active.conversation, original);
        assert!(active.derived_memory.is_none());
    }
}
#[test]
fn incomplete_summary_discards_partial_and_can_accept_a_later_complete_response() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    let first = prepare(&shared, &mut active);
    let run = active.run.clone();
    let events = vec![
        ProviderEvent::TextDelta {
            item_key: "partial-summary".into(),
            text: "unaccepted partial summary".into(),
        },
        ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Incomplete,
            Usage::new(None, None, UsageFinality::Final),
            None,
        )),
    ];
    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            events,
            &mut StreamedPrefix::default()
        )
        .unwrap_or_else(|terminal| panic!("recovery failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    assert_eq!(active.conversation, original);
    assert!(active.derived_memory.is_none());
    let retry = prepare(&shared, &mut active);
    assert_eq!(first.conversation(), retry.conversation());
    ingest_summary(
        &shared,
        &mut active,
        &run,
        stop("Complete verified summary."),
        &mut StreamedPrefix::default(),
    )
    .unwrap_or_else(|terminal| panic!("acceptance failed: {:?}", terminal.error));
    assert!(active.pending_compaction.is_none());
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Complete verified summary.")
    );
}
#[tokio::test]
async fn model_hooks_disable_summary_optimizations_and_deny_summary_dispatch() {
    use nxa_core::hooks::{HookFailure, HookRegistration};

    let provider = Arc::new(ParallelMapProvider::default());
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let runtime = runtime
        .with_run_hooks(vec![RunHook {
            registration: HookRegistration::with_default_timeout(
                "deny-model",
                HookPoint::BeforeModelRequest,
                true,
            )
            .unwrap(),
            invoke: Arc::new(|_, _, _, _| Box::pin(async { Err(HookFailure::Disconnected) })),
        }])
        .unwrap();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410))
            .expect("answer");
    active.model_hooks_present = true;
    let original = active.conversation.clone();
    let run = active.run.clone();
    assert!(matches!(
        prepare_context_request_inner(&runtime.shared, &mut active, &turn()),
        Ok(PreparedContextRequest::Request(_))
    ));
    assert!(
        active
            .pending_compaction
            .as_ref()
            .is_some_and(|stage| !stage.summary_map),
        "model hooks must disable the parallel map shortcut"
    );
    let mut active = active;
    active.context_management.background_summary = true;
    assert!(start_background_summary_locked(&runtime, &mut active, &run).is_ok());
    assert!(
        active.background_summary.is_none(),
        "model hooks must disable the background summary shortcut"
    );
    runtime.shared.state.lock().await.active = Some(active);
    let terminal = runtime
        .on_calling_model(&run)
        .await
        .expect_err("required model hook denial must stop summary dispatch");
    assert_eq!(terminal.outcome, RunOutcome::Refused);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().expect("active run");
    assert_eq!(active.conversation, original);
    assert!(active.derived_memory.is_none());
}
#[tokio::test]
async fn explicit_summary_cap_and_route_apply_only_to_summary_requests() {
    let provider = Arc::new(SummaryRouteProvider::default());
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).unwrap();
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "historical fact ".repeat(2_200)).unwrap();
    let run = active.run.clone();
    active.summary_max_output_tokens = provider.summary_max_output_tokens_for_run(&run);
    runtime.shared.state.lock().await.active = Some(active);
    assert!(matches!(
        runtime.on_calling_model(&run).await,
        Ok(RunState::CallingModel)
    ));
    {
        let summary_requests = provider.summary_requests.lock().unwrap();
        assert_eq!(summary_requests.len(), 1, "summary routed separately");
        assert_eq!(summary_requests[0].max_output_tokens(), Some(777));
        assert_eq!(summary_requests[0].instructions().agent(), SUMMARY_PROMPT);
        assert!(
            provider.task_requests.lock().unwrap().is_empty(),
            "task model was not used for the summary"
        );
    }
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert!(active.pending_compaction.is_none());
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Summary from configured summary model.")
    );
}
#[test]
fn impossible_chunk_prefix_fails_without_spinning() {
    let items = vec![
        ModelContextItem::user_text("old task").unwrap(),
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(400)).unwrap(),
    ];
    // The continuation prefix alone exceeds this budget; a zero-capacity
    // pass must stop instead of retaining an empty chunk forever.
    assert!(summary_source_chunks(&items, 60).is_empty());
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(978, ContextWindowSource::Configured).unwrap());
    let budget = preferred_summary_chunk_budget(&shared, &active, &turn())
        .unwrap_or_else(|terminal| panic!("budget failed: {:?}", terminal.error));
    assert_eq!(budget, 60);
    let terminal = match prepare_context_request(&shared, &mut active, &turn()) {
        Ok(_) => panic!("unrepresentable summary chunk was accepted"),
        Err(terminal) => terminal,
    };
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert!(active.pending_compaction.is_none());
}
#[tokio::test]
async fn admitted_run_freezes_summary_route_and_provider_override() {
    let base = Arc::new(ConfiguredSummaryProvider {
        task_window: 65_536,
        summary_settings: None,
        summary_cap: Some(1_111),
        task_requests: StdMutex::new(Vec::new()),
        summary_requests: StdMutex::new(Vec::new()),
    });
    let overridden = Arc::new(ConfiguredSummaryProvider {
        task_window: 16_384,
        summary_settings: Some(nxa_core::ContextManagementSettings {
            window: Some(ContextWindow::new(32_768, ContextWindowSource::Configured).unwrap()),
            policy: ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize)
                .unwrap(),
            ..Default::default()
        }),
        summary_cap: Some(888),
        task_requests: StdMutex::new(Vec::new()),
        summary_requests: StdMutex::new(Vec::new()),
    });
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        base.clone(),
        Vec::new(),
    );
    let runtime = runtime
        .with_provider(overridden.clone())
        .expect("provider override admits");
    let session = SessionId::new("route").unwrap();
    runtime
        .shared
        .state
        .lock()
        .await
        .history
        .push_back(RetainedExchange {
            session: session.clone(),
            items: vec![
                ModelContextItem::user_text("old task").unwrap(),
                ModelContextItem::assistant_text("old-answer", "historical fact ".repeat(4_000))
                    .unwrap(),
            ],
            derived_memory: None,
        });
    let _events = submit_and_finish(&runtime, &mut streams, "route", "task").await;
    let summary_requests = overridden.summary_requests.lock().unwrap();
    assert_eq!(
        summary_requests.len(),
        1,
        "override provider handled summary"
    );
    assert_eq!(summary_requests[0].max_output_tokens(), Some(888));
    assert_eq!(
        summary_requests[0].context_management().window,
        Some(ContextWindow::new(32_768, ContextWindowSource::Configured).unwrap())
    );
    assert!(base.summary_requests.lock().unwrap().is_empty());
    assert_eq!(overridden.task_requests.lock().unwrap().len(), 1);
}
