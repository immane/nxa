use super::*;

#[test]
fn failed_run_preserves_projected_uncertainty_without_native_tool_records() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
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
            let evidence = ModelContextItem::assistant_text(
                nxa_context::EVIDENCE_KEY,
                format!(
                    "{}call=old-call effect=Unknown",
                    nxa_context::EVIDENCE_LABEL
                ),
            )
            .unwrap();
            active.conversation.push(evidence.clone());
            active
                .conversation
                .push(ModelContextItem::assistant_text("partial", "uncommitted analysis").unwrap());
            let run = active.run.clone();
            runtime.shared.state.lock().await.active = Some(active);
            runtime.finish_run(&run, RunOutcome::Failed, None).await;
            let state = runtime.shared.state.lock().await;
            assert!(!state.history_safety_exhausted);
            let retained = &state.history.back().expect("retained evidence").items;
            assert_eq!(retained.len(), 2);
            assert_eq!(retained[1], evidence);
        });
}
#[test]
fn terminal_outcome_slot_for_dispatched_call_becomes_retained_tool_result() {
    check_terminal_slot(true);
    check_terminal_slot(false);
}
#[test]
fn private_outcome_builders_are_exact_and_untruncated() {
    let denied = denied_outcome("denied by policy");
    assert_eq!(denied.status(), ExecutionStatus::Denied);
    assert_eq!(denied.effect(), EffectState::NotStarted);
    assert_eq!(denied.evidence(), Evidence::HostObserved);
    assert_eq!(denied.content(), "denied by policy");
    assert!(!denied.is_truncated());

    let cancelled = cancelled_outcome("cancelled while queued");
    assert_eq!(cancelled.status(), ExecutionStatus::Cancelled);
    assert_eq!(cancelled.effect(), EffectState::Unknown);
    assert_eq!(cancelled.evidence(), Evidence::Uncertain);
    assert_eq!(cancelled.content(), "cancelled while queued");
    assert!(!cancelled.is_truncated());

    let timed_out = timeout_outcome("deadline exhausted");
    assert_eq!(timed_out.status(), ExecutionStatus::TimedOut);
    assert_eq!(timed_out.effect(), EffectState::Unknown);
    assert_eq!(timed_out.evidence(), Evidence::Uncertain);
    assert_eq!(timed_out.content(), "deadline exhausted");
    assert!(!timed_out.is_truncated());

    let failed = failed_outcome("worker failed");
    assert_eq!(failed.status(), ExecutionStatus::Failed);
    assert_eq!(failed.effect(), EffectState::Unknown);
    assert_eq!(failed.evidence(), Evidence::Uncertain);
    assert_eq!(failed.content(), "worker failed");
    assert!(!failed.is_truncated());
}
