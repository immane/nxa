use super::*;

#[test]
fn submit_does_not_bypass_uncertain_history_protection() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let mut limits = Limits::m0_test();
        limits.retained_context_items = 3;
        let (runtime, mut streams) = Runtime::new(
            RuntimeConfig {
                limits,
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            Arc::new(NoopProvider),
            Vec::new(),
        );
        let mut previous = context_run();
        let mut exchange = context_exchange(&previous.run, 0, 1);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::Unknown,
                Evidence::Uncertain,
                "unknown effects",
                false,
            )
            .expect("outcome");
        }
        previous.conversation.extend(exchange);
        let session = previous.session.clone();
        let before = previous.conversation.clone();
        runtime
            .shared
            .state
            .lock()
            .await
            .history
            .push_back(RetainedExchange {
                session: session.clone(),
                items: previous.conversation,
                derived_memory: None,
            });
        let response = runtime
            .submit(
                SubmitCommand::new(
                    RequestId::new("req-next").expect("request"),
                    session,
                    "next task",
                    "m0-test",
                )
                .expect("submit"),
            )
            .await;
        assert_eq!(response.reply(), CommandReply::Accepted);
        while let Some(event) = streams.control.recv().await {
            if let EventPayload::RunFinished(finished) = event.payload() {
                assert_eq!(
                    finished.outcome(),
                    RunOutcome::LimitReached,
                    "NoopProvider would fail if called"
                );
                break;
            }
        }
        assert_eq!(runtime.shared.state.lock().await.history[0].items, before);
    });
}
#[test]
fn completed_uncertain_history_overflow_blocks_future_model_work() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let mut limits = Limits::m0_test();
        limits.retained_context_items = 3;
        let (runtime, _streams) = Runtime::new(
            RuntimeConfig {
                limits,
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            Arc::new(NoopProvider),
            Vec::new(),
        );
        let mut active = context_run();
        let mut exchange = context_exchange(&active.run, 0, 1);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::Unknown,
                Evidence::Uncertain,
                "unknown effects",
                false,
            )
            .expect("outcome");
        }
        active.conversation.extend(exchange);
        active
            .dispatched_calls
            .insert(CallId::new("call-0").expect("call"));
        let run = active.run.clone();
        {
            let mut state = runtime.shared.state.lock().await;
            state.history.push_back(RetainedExchange {
                session: active.session.clone(),
                items: active.conversation.clone(),
                derived_memory: None,
            });
            state.active = Some(active);
        }
        runtime.finish_run(&run, RunOutcome::Completed, None).await;
        {
            let mut state = runtime.shared.state.lock().await;
            assert!(state.history_safety_exhausted);
            assert_eq!(state.history.len(), 1, "cache remains bounded");
            assert_eq!(
                state.last.as_ref().expect("finished").outcome,
                RunOutcome::Completed
            );
            state.active = Some(context_run());
        }
        assert_eq!(
            runtime
                .on_preparing(&run)
                .await
                .expect_err("unsafe history cannot authorize model work")
                .outcome,
            RunOutcome::LimitReached
        );
    });
}
#[test]
fn history_omission_markers_are_bounded_with_a_global_fallback() {
    let mut state = State {
        active: None,
        restore_busy: false,
        last: None,
        history: VecDeque::new(),
        history_omissions: Vec::new(),
        history_omission_fallback_items: 0,
        history_safety_exhausted: false,
        durable_sessions: HashSet::new(),
        quarantine: Vec::new(),
        next_quarantine_id: 0,
    };
    for index in 0..=MAX_HISTORY_OMISSION_SESSIONS {
        mark_history_omitted(
            &mut state,
            SessionId::new(format!("session-{index}")).expect("session"),
            3,
        );
    }
    assert_eq!(state.history_omissions.len(), MAX_HISTORY_OMISSION_SESSIONS);
    assert_eq!(state.history_omission_fallback_items, 3);
}
