use super::*;

#[test]
fn explicit_cancellation_preserves_unconfirmed_worker_diagnostic_through_finalization() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("cancel-diagnostic");
    test_rt().block_on(async {
        let mut active = active_for(&run);
        active.cancelled = true;
        install(&bed, active).await;
        let error = runtime_error(ErrorCategory::Cancelled, "provider termination unconfirmed");
        bed.runtime
            .set_terminal(&run, RunOutcome::Cancelled, Some(error.clone()))
            .await;
        assert_eq!(
            bed.runtime.take_terminal(&run).await,
            (RunOutcome::Cancelled, Some(error.clone()))
        );
        // A stale non-cancellation result cannot replace either the user's
        // cancellation or the retained diagnostic about the live worker.
        bed.runtime
            .finish_run(
                &run,
                RunOutcome::Failed,
                Some(runtime_error(ErrorCategory::Internal, "stale failure")),
            )
            .await;
        let event = bed.control.recv().await.unwrap();
        let EventPayload::RunFinished(finished) = event.payload() else {
            panic!("terminal event")
        };
        assert_eq!(finished.outcome(), RunOutcome::Cancelled);
        assert_eq!(finished.error(), Some(&error));
    });
}
#[test]
fn a_wake_that_does_not_cancel_never_abandons_the_model_worker() {
    let (gate, mut handle) = gate();
    let mut bed = make_bed(
        Limits::m0_test(),
        false,
        vec![stop_turn("ingested")],
        Some(gate),
        None,
    );
    let run = run_id("wake-provider");
    let rt = test_rt();
    rt.block_on(async {
        let active = active_for(&run);
        // A stored wake permit with no cancellation behind it: the worker
        // is still owned and its batch must still be ingested.
        active.wake.notify_one();
        install(&bed, active).await;

        let (step, ()) = tokio::join!(
            bed.runtime.on_calling_model(&run),
            await_worker(&mut handle),
        );
        let Err(terminal) = step else {
            panic!("an ingested stop turn is a terminal completion");
        };
        assert_eq!(terminal.outcome, RunOutcome::Completed);
        assert!(terminal.error.is_none());
        assert_eq!(bed.provider.call_count(), 1);
        let event = bed
            .data
            .try_recv()
            .expect("the batch after the stray wake is published");
        assert!(
            matches!(event.payload(), EventPayload::AssistantTextDelta(fragment) if fragment.text == "ingested"),
            "the batch after the stray wake is ingested, not dropped"
        );
        assert!(bed.data.try_recv().is_err());
        let model_request = bed
            .control
            .try_recv()
            .expect("request metadata is published before provider dispatch");
        assert!(matches!(
            model_request.payload(),
            EventPayload::ModelRequestStarted { .. }
        ));
        let response = bed
            .control
            .try_recv()
            .expect("response validation metadata follows the provider batch");
        assert!(matches!(
            response.payload(),
            EventPayload::ModelRequestFinished { response_validated: true, .. }
        ));
        let usage = bed
            .control
            .try_recv()
            .expect("the ingested turn published its usage update");
        assert!(matches!(usage.payload(), EventPayload::UsageUpdated(_)));
        assert!(bed.control.try_recv().is_err());
        assert_eq!(
            inspect(&bed, |active| (active.next_seq, active.last_seq, active.data_dropped))
                .await,
            Some((4, Some(3), false)),
            "request metadata, one text delta, usage, and response metadata hold sequences 0..3: \
             a stray wake consumes none and drops nothing"
        );
        assert_eq!(
            inspect(&bed, |active| active.force_terminal.is_none()).await,
            Some(true),
            "a stray wake forces no terminal"
        );
    });
}
#[test]
fn a_wake_that_does_not_cancel_never_abandons_the_tool_worker() {
    let (gate, mut handle) = gate();
    let mut bed = make_bed(Limits::m0_test(), false, Vec::new(), None, Some(gate));
    let run = run_id("wake-tool");
    let rt = test_rt();
    rt.block_on(async {
        let call = read_call(&run, call_id("woken"));
        let mut active = active_for(&run);
        active.wake.notify_one();
        active.current = Some(current_call(&call, None));
        install(&bed, active).await;

        let (step, ()) = tokio::join!(bed.runtime.on_executing(&run), await_worker(&mut handle),);
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(
            bed.read.execution_count(),
            1,
            "a stray wake never cancels, retries, or double-dispatches a live call"
        );
        assert_eq!(
            inspect(&bed, recorded).await,
            Some((
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                "test double executed".to_owned(),
            )),
            "the worker's own outcome is recorded, not a cancellation"
        );
        assert_eq!(
            inspect(&bed, |active| active.force_terminal.is_none()).await,
            Some(true),
            "a stray wake forces no terminal"
        );
        let started = bed.control.try_recv().expect("the dispatch was announced");
        assert!(matches!(started.payload(), EventPayload::ToolStarted(_)));
        assert!(bed.control.try_recv().is_err());
    });
}
#[test]
fn interrupted_store_worker_is_owned_and_does_not_block_runtime_state() {
    for cancel in [true, false] {
        let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
        let run = run_id("blocked-store");
        let mut active = active_for(&run);
        let (gate, mut handle) = gate();
        test_rt().block_on(async {
            if !cancel {
                active.deadline = StdInstant::now() + Duration::from_millis(100);
            }
            let token = active.token.clone();
            let wake = active.wake.clone();
            install(&bed, active).await;
            let worker = tokio::task::spawn_blocking(move || {
                gate.wait();
                Ok::<(), AgentError>(())
            });
            handle.entered.recv().await.unwrap();
            if cancel {
                token.cancel();
                wake.notify_one();
            }
            let result = tokio::time::timeout(
                Duration::from_secs(1),
                bed.runtime
                    .await_store(&run, worker, StoreWait::CancelAware),
            )
            .await
            .unwrap();
            assert!(result.is_err());
            {
                let state = bed.shared.state.lock().await;
                assert_eq!(state.quarantine.len(), 1);
                let active = state.active.as_ref().unwrap();
                assert_eq!(
                    active.terminal,
                    Some(if cancel {
                        RunOutcome::Cancelled
                    } else {
                        RunOutcome::LimitReached
                    })
                );
                assert!(active.persistence_error.is_some());
            }
            assert!(bed.shared.store_uncertain.load(Ordering::SeqCst));
            handle.release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(1), async {
                while !bed.shared.state.lock().await.quarantine.is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(
                bed.shared.store_uncertain.load(Ordering::SeqCst),
                "late completion does not make an interrupted write safe to retry"
            );
            let reply = bed
                .runtime
                .submit(
                    SubmitCommand::new(
                        RequestId::new("req-unresolved-store").unwrap(),
                        session_id(),
                        "continue",
                        "profile",
                    )
                    .unwrap(),
                )
                .await;
            assert_eq!(reply.reply(), CommandReply::Rejected);
            let error = reply.error().expect("storage refusal explains recovery");
            assert_eq!(error.category(), ErrorCategory::StorageFailure);
            assert!(error.message().contains("restore the saved session"));
        });
    }
}
