use super::*;

#[test]
fn omission_marker_survives_failed_run_and_clears_after_completed_cache() {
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
        let mut active = context_run();
        let session = active.session.clone();
        let failed_run = active.run.clone();
        active.pending_omission_items = 3;
        active
            .conversation
            .push(context_notice_item().unwrap_or_else(|_| panic!("notice")));
        {
            let mut state = runtime.shared.state.lock().await;
            state.history_omissions.push(HistoryOmission {
                session: session.clone(),
                removed_items: 3,
            });
            state.active = Some(active);
        }
        runtime
            .finish_run(&failed_run, RunOutcome::Failed, None)
            .await;
        assert_eq!(
            runtime.shared.state.lock().await.history_omissions[0].removed_items,
            3,
            "failed runs do not acknowledge an omission notice"
        );

        let mut completed = context_run();
        completed.pending_omission_items = 3;
        completed
            .conversation
            .push(context_notice_item().unwrap_or_else(|_| panic!("notice")));
        let completed_run = completed.run.clone();
        runtime.shared.state.lock().await.active = Some(completed);
        runtime
            .finish_run(&completed_run, RunOutcome::Completed, None)
            .await;
        assert!(
            runtime
                .shared
                .state
                .lock()
                .await
                .history_omissions
                .is_empty(),
            "a completed cached exchange carries the notice forward"
        );
    });
}
#[test]
fn failed_run_with_uncertain_effect_retains_evidence_for_future_model_work() {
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
        let mut active = context_run();
        active.outcomes.push(OutcomeSummary {
            call: CallId::new("call-0").expect("call"),
            status: ExecutionStatus::TimedOut,
            effect: EffectState::Unknown,
            evidence: Evidence::Uncertain,
        });
        let mut exchange = context_exchange(&active.run, 0, 1);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::TimedOut,
                EffectState::Unknown,
                Evidence::Uncertain,
                "tool outcome is uncertain",
                false,
            )
            .expect("outcome");
        }
        active.conversation.extend(exchange);
        let queued = context_exchange(&active.run, 1, 1);
        active.conversation.push(queued[0].clone());
        active
            .dispatched_calls
            .insert(CallId::new("call-0").expect("call"));
        let run = active.run.clone();
        runtime.shared.state.lock().await.active = Some(active);

        runtime.finish_run(&run, RunOutcome::Failed, None).await;
        let state = runtime.shared.state.lock().await;
        assert!(!state.history_safety_exhausted);
        assert!(
            state.history.iter().any(|exchange| {
                exchange.items.iter().any(|item| {
                    matches!(
                        item,
                        ModelContextItem::ToolResult { outcome, .. }
                            if outcome.effect() == EffectState::Unknown
                                && outcome.evidence() == Evidence::Uncertain
                    )
                })
            }),
            "failed-run uncertain evidence is retained for the next request"
        );
        let retained = &state.history.back().expect("retained exchange").items;
        let assistant_calls: Vec<CallId> = retained
            .iter()
            .filter_map(|item| match item {
                ModelContextItem::AssistantCall { call, .. } => Some(call.call().clone()),
                _ => None,
            })
            .collect();
        let results: Vec<CallId> = retained
            .iter()
            .filter_map(|item| match item {
                ModelContextItem::ToolResult { call, .. } => Some(call.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(assistant_calls, vec![CallId::new("call-0").expect("call")]);
        assert_eq!(
            results, assistant_calls,
            "no incomplete queued call is retained"
        );
        assert_eq!(
            state.last.as_ref().expect("finished").outcome,
            RunOutcome::Failed
        );
    });
}
