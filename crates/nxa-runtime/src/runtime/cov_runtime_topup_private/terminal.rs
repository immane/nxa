use super::*;

#[test]
fn incomplete_and_partial_failed_responses_feed_host_note_without_candidates() {
    for incomplete in [true, false] {
        let mut limits = Limits::m0_test();
        if !incomplete {
            limits.max_model_turns_per_run = 1;
        }
        let bed = make_bed(limits, true, vec![stop_turn("recovered")], None, None);
        let run = run_id("partial-recovery");
        test_rt().block_on(async {
            let active = active_for(&run);
            let original = active.conversation.clone();
            install(&bed, active).await;
            let mut events = vec![
                ProviderEvent::TextDelta {
                    item_key: "partial".into(),
                    text: "unfinished response".into(),
                },
                ProviderEvent::ToolCallReady(
                    CallCandidate::new("candidate", "reference", "host_read", "{}").unwrap(),
                ),
            ];
            events.push(if incomplete {
                ProviderEvent::TurnFinished(TurnFinished::new(
                    FinishReason::Incomplete,
                    Usage::new(None, None, UsageFinality::Final),
                    None,
                ))
            } else {
                ProviderEvent::Failed(
                    AgentError::new(
                        ErrorCategory::Timeout,
                        "provider response interrupted",
                        RetryGuidance::RetryAfterBackoff,
                    )
                    .unwrap(),
                )
            });
            let mut prefix = StreamedPrefix::default();
            bed.runtime
                .publish_provisional(&run, &turn_id("partial"), events[0].clone(), &mut prefix)
                .await;
            assert!(matches!(
                bed.runtime
                    .ingest_model_batch(&run, &turn_id("partial"), events, &mut prefix)
                    .await,
                Ok(RunState::CallingModel)
            ));
            assert_eq!(
                inspect(&bed, |active| active.conversation.clone()).await,
                Some(original)
            );
            assert_eq!(
                inspect(&bed, |active| (
                    active.calls_used,
                    active.call_seq,
                    active.queue.len()
                ))
                .await,
                Some((0, 0, 0))
            );
            assert_eq!(
                bed.runtime
                    .on_calling_model(&run)
                    .await
                    .expect_err("completed")
                    .outcome,
                RunOutcome::Completed
            );
            assert_eq!(bed.read.execution_count(), 0);
            assert_eq!(
                inspect(&bed, |active| active.response_recovery_note).await,
                Some(None),
                "an accepted response clears the abandoned-invocation notice"
            );
            if !incomplete {
                assert_eq!(
                    inspect(&bed, |active| (
                        active.turns_used,
                        active.access_failure_attempts
                    ))
                    .await,
                    Some((1, 0))
                );
            }
        });
        let requests = bed.provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "no replay of the failed invocation");
        assert!(requests[0].context_note().contains("discarded"));
        assert!(!format!("{:?}", requests[0].conversation()).contains("unfinished response"));
    }
}
#[test]
fn a_step_refuses_a_run_the_retained_state_does_not_own() {
    let mut bed = make_bed(
        Limits::m0_test(),
        true,
        vec![stop_turn("ignored")],
        None,
        None,
    );
    let live = run_id("live");
    let stale = run_id("stale");
    let rt = test_rt();
    rt.block_on(async {
        install(&bed, active_for(&live)).await;

        assert_cancelled(bed.runtime.on_calling_model(&stale).await);
        assert_cancelled(
            bed.runtime
                .ingest_model_batch(
                    &stale,
                    &turn_id("stale"),
                    stop_turn("ignored"),
                    &mut StreamedPrefix::default(),
                )
                .await,
        );
        assert_cancelled(bed.runtime.on_validating(&stale).await);
        assert_cancelled(bed.runtime.on_awaiting(&stale).await);
        assert_cancelled(bed.runtime.on_executing(&stale).await);
        assert_cancelled(bed.runtime.on_recording(&stale).await);

        bed.runtime
            .set_terminal(&stale, RunOutcome::Completed, None)
            .await;
        assert_eq!(
            inspect(&bed, |active| active.terminal).await,
            Some(None),
            "a stale identity never decides the retained run"
        );

        assert_eq!(
            bed.runtime.take_terminal(&stale).await,
            (RunOutcome::Cancelled, None),
            "an unknown run has no terminal to report"
        );

        assert!(
            bed.runtime
                .publish_control(&stale, usage_payload())
                .await
                .is_err(),
            "a stale identity publishes nothing"
        );
        assert!(bed.control.try_recv().is_err());

        bed.runtime
            .finish_run(&stale, RunOutcome::Failed, None)
            .await;
        assert_eq!(
            inspect(&bed, |active| active.run.clone()).await,
            Some(live.clone()),
            "the retained run is restored, never replaced"
        );
        assert_eq!(
            inspect(&bed, |active| active.finished_sent).await,
            Some(false),
            "a stale finalization never marks the retained run finished"
        );
        let state = bed.shared.state.lock().await;
        assert!(state.last.is_none(), "no finished run is recorded");
        drop(state);
        assert!(bed.control.try_recv().is_err());
        assert_eq!(bed.provider.call_count(), 0);
    });
}
#[test]
fn terminal_bookkeeping_ignores_a_missing_or_already_decided_run() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let missing = run_id("missing");
    let rt = test_rt();
    rt.block_on(async {
        bed.runtime
            .set_terminal(&missing, RunOutcome::Completed, None)
            .await;
        assert_eq!(
            bed.runtime.take_terminal(&missing).await,
            (RunOutcome::Cancelled, None)
        );
        assert!(
            bed.runtime
                .publish_control(&missing, started_payload())
                .await
                .is_err()
        );
        bed.runtime
            .finish_run(&missing, RunOutcome::Failed, None)
            .await;
        let state = bed.shared.state.lock().await;
        assert!(state.active.is_none());
        assert!(state.last.is_none(), "a missing run records no run");
        drop(state);
        assert!(bed.control.try_recv().is_err());

        // A run that already decided its terminal keeps the first decision.
        let decided = run_id("decided");
        let mut active = active_for(&decided);
        active.terminal = Some(RunOutcome::Cancelled);
        install(&bed, active).await;
        bed.runtime
            .set_terminal(&decided, RunOutcome::Completed, None)
            .await;
        assert_eq!(
            inspect(&bed, |active| active.terminal).await,
            Some(Some(RunOutcome::Cancelled)),
            "the first terminal decision stands"
        );
        assert_eq!(
            inspect(&bed, |active| active.terminal_error.is_none()).await,
            Some(true),
            "a refused decision adds no cause"
        );
    });
}
#[test]
fn finalization_does_not_claim_a_terminal_delivered_to_a_closed_channel() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("terminal-undelivered");
    let rt = test_rt();
    rt.block_on(async {
        install(&bed, active_for(&run)).await;
        drop(bed.control);

        bed.runtime
            .finish_run(&run, RunOutcome::Completed, None)
            .await;

        let state = bed.shared.state.lock().await;
        let last = state.last.as_ref().expect("finalized run is retained");
        assert!(!last.terminal_delivered);
        assert!(last.truncated, "closed control delivery remains observable");
        drop(state);
        assert!(
            bed.shared
                .outbox
                .lock()
                .expect("control outbox readable")
                .is_empty(),
            "finalization clears undeliverable events after recording their status"
        );
        assert!(!bed.shared.flushing.load(Ordering::SeqCst));
    });
}
