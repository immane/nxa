use super::*;

#[test]
fn delayed_quarantined_backend_marks_the_active_run_failed() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("delayed-backend");
    let call = call_id("delayed");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        let outcome = ToolOutcome::new(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            "late worker completion",
            false,
        )
        .unwrap();
        let handle = tokio::spawn(async move { (outcome, BackendState::Unavailable) });
        bed.runtime.quarantine_tool(&run, call, handle).await;
        for _ in 0..100 {
            let state = bed.shared.state.lock().await;
            if let Some(active) = state.active.as_ref()
                && active.terminal.is_some()
            {
                break;
            }
            drop(state);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let state = bed.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.terminal, Some(RunOutcome::Failed));
        assert_eq!(
            active.terminal_error.as_ref().map(AgentError::category),
            Some(ErrorCategory::ToolFailure)
        );
        assert!(state.quarantine.is_empty());
    });
}
