use super::*;

#[test]
fn access_recovery_backoff_observes_cancel_and_deadline_without_dispatch() {
    for cancelled in [true, false] {
        let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
        let run = run_id("backoff-controls");
        test_rt().block_on(async {
            let mut active = active_for(&run);
            if !cancelled {
                active.deadline = StdInstant::now();
            }
            let token = active.token.clone();
            let wake = active.wake.clone();
            install(&bed, active).await;
            let recovery_turn = turn_id("recovery");
            let error = runtime_error(ErrorCategory::Timeout, "provider response interrupted");
            let wait = bed
                .runtime
                .wait_provider_recovery(&run, &recovery_turn, &error);
            let cancel = async {
                tokio::task::yield_now().await;
                if cancelled {
                    token.cancel();
                    wake.notify_one();
                }
            };
            let (result, ()) = tokio::join!(wait, cancel);
            let terminal = result.expect_err("backoff interrupted");
            assert_eq!(
                terminal.outcome,
                if cancelled {
                    RunOutcome::Cancelled
                } else {
                    RunOutcome::LimitReached
                }
            );
            assert_eq!(bed.provider.call_count(), 0);
        });
    }
}
#[test]
fn explicit_cancel_dominates_terminal_until_finalization_but_internal_cancel_does_not() {
    for explicit in [true, false] {
        let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
        let run = run_id("terminal-arbitration");
        test_rt().block_on(async {
            let mut active = active_for(&run);
            active.cancelled = explicit;
            active.token.cancel();
            active.terminal = Some(RunOutcome::Completed);
            install(&bed, active).await;
            bed.runtime
                .set_terminal(
                    &run,
                    RunOutcome::LimitReached,
                    Some(runtime_error(
                        ErrorCategory::ResourceLimit,
                        "stream overflow",
                    )),
                )
                .await;
            if explicit {
                assert_eq!(
                    bed.runtime.take_terminal(&run).await,
                    (RunOutcome::Cancelled, None)
                );
            }
            // Cancellation arriving after take_terminal must still win in finish_run.
            bed.runtime
                .finish_run(
                    &run,
                    RunOutcome::LimitReached,
                    Some(runtime_error(
                        ErrorCategory::ResourceLimit,
                        "stream overflow",
                    )),
                )
                .await;
            let event = bed.control.recv().await.unwrap();
            let EventPayload::RunFinished(finished) = event.payload() else {
                panic!("terminal event")
            };
            assert_eq!(
                finished.outcome(),
                if explicit {
                    RunOutcome::Cancelled
                } else {
                    RunOutcome::LimitReached
                }
            );
            if !explicit {
                assert_eq!(
                    finished.error().unwrap().category(),
                    ErrorCategory::ResourceLimit
                );
            }
        });
    }
}
#[test]
fn a_step_for_an_unowned_run_is_a_bare_cancellation() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("absent");
    let rt = test_rt();
    rt.block_on(async {
        assert_cancelled(bed.runtime.on_preparing(&run).await);
        assert_cancelled(bed.runtime.on_calling_model(&run).await);
        assert_cancelled(
            bed.runtime
                .ingest_model_batch(
                    &run,
                    &turn_id("absent"),
                    stop_turn("ignored"),
                    &mut StreamedPrefix::default(),
                )
                .await,
        );
        assert_cancelled(bed.runtime.on_validating(&run).await);
        assert_cancelled(bed.runtime.on_awaiting(&run).await);
        assert_cancelled(bed.runtime.on_executing(&run).await);
        assert_cancelled(bed.runtime.on_recording(&run).await);
        assert_eq!(
            bed.provider.call_count(),
            0,
            "no step for an unowned run reaches the provider"
        );
        assert_eq!(bed.read.execution_count(), 0);
        assert_eq!(bed.write.execution_count(), 0);
    });
}
#[test]
fn the_run_disappearing_mid_tool_execution_cancels_the_step() {
    // The exact state a supervised driver failure leaves behind: the
    // blocking worker is live while the runtime no longer retains its run.
    let (gate, mut handle) = gate();
    let bed = make_bed(Limits::m0_test(), false, Vec::new(), None, Some(gate));
    let run = run_id("vanishing");
    let rt = test_rt();
    rt.block_on(async {
        let call = read_call(&run, call_id("orphaned"));
        install(&bed, active_for(&run)).await;
        {
            let mut state = bed.shared.state.lock().await;
            let mut active = state.active.take().expect("the run is retained");
            active.current = Some(current_call(&call, None));
            state.active = Some(active);
        }

        let (step, ()) = tokio::join!(bed.runtime.on_executing(&run), async {
            handle.entered.recv().await;
            // The worker is inside its blocking section when the retained
            // run disappears underneath the executing step.
            bed.shared.state.lock().await.active = None;
            let _ = handle.release.send(());
        });
        assert_cancelled(step);
        assert_eq!(bed.read.execution_count(), 1);
    });
}
#[test]
fn a_replaced_run_mid_tool_execution_cancels_the_step() {
    let (gate, mut handle) = gate();
    let bed = make_bed(Limits::m0_test(), false, Vec::new(), None, Some(gate));
    let run = run_id("replaced");
    let rt = test_rt();
    rt.block_on(async {
        let call = read_call(&run, call_id("replaced"));
        install(&bed, active_for(&run)).await;
        {
            let mut state = bed.shared.state.lock().await;
            let mut active = state.active.take().expect("the run is retained");
            active.current = Some(current_call(&call, None));
            state.active = Some(active);
        }

        let (step, ()) = tokio::join!(bed.runtime.on_executing(&run), async {
            handle.entered.recv().await;
            // A different run now owns the slot the step resumes into.
            let mut state = bed.shared.state.lock().await;
            let mut active = state.active.take().expect("the run is retained");
            active.run = run_id("successor");
            active.current = None;
            state.active = Some(active);
            let _ = handle.release.send(());
        });
        assert_cancelled(step);
    });
}
#[test]
fn finish_run_reports_an_unknown_cancellation_for_an_unreported_call() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("unreported-call");
    let rt = test_rt();
    rt.block_on(async {
        let call = write_call(&run, call_id("never-reported"));
        let mut active = active_for(&run);
        // The call was admitted and dispatched, but no outcome was ever
        // recorded for it: the honest record is an unknown cancellation.
        active.current = Some(current_call(&call, None));
        install(&bed, active).await;

        bed.runtime
            .finish_run(&run, RunOutcome::Cancelled, None)
            .await;

        let reported = bed
            .control
            .try_recv()
            .expect("an unreported call is reported honestly, not dropped");
        let EventPayload::ToolFinished(info) = reported.payload() else {
            panic!("an unreported call is published as ToolFinished");
        };
        assert_eq!(info.call, *call.call());
        assert_eq!(info.outcome.status(), ExecutionStatus::Cancelled);
        assert_eq!(info.outcome.effect(), EffectState::Unknown);
        assert_eq!(info.outcome.evidence(), Evidence::Uncertain);
        assert_eq!(
            info.outcome.content(),
            "run ended before the tool outcome was recorded"
        );

        let terminal = bed
            .control
            .try_recv()
            .expect("the terminal follows the honest cancellation");
        assert!(terminal.is_terminal());
        assert!(bed.control.try_recv().is_err());
        let state = bed.shared.state.lock().await;
        let last = state.last.as_ref().expect("the finished run is retained");
        assert_eq!(last.outcomes.len(), 1);
        assert_eq!(last.outcomes[0].status, ExecutionStatus::Cancelled);
        assert_eq!(last.outcomes[0].effect, EffectState::Unknown);
        assert_eq!(last.outcomes[0].evidence, Evidence::Uncertain);
    });
}
#[test]
fn cancelled_or_expired_run_observes_completed_store_write_without_poisoning() {
    for cancel in [true, false] {
        let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
        let run = run_id("completed-store");
        let mut active = active_for(&run);
        if cancel {
            active.token.cancel();
        } else {
            active.deadline = StdInstant::now();
        }
        test_rt().block_on(async {
            install(&bed, active).await;
            let worker = tokio::task::spawn_blocking(|| Ok::<_, AgentError>(42));
            let result = bed
                .runtime
                .await_store(&run, worker, StoreWait::CancelAware)
                .await;
            assert_eq!(result.unwrap(), 42);
            assert!(!bed.shared.store_uncertain.load(Ordering::SeqCst));
            let state = bed.shared.state.lock().await;
            assert!(state.quarantine.is_empty());
            assert!(state.active.as_ref().unwrap().persistence_error.is_none());
        });
    }
}
#[test]
fn cancelled_tool_result_is_saved_and_same_session_accepts_next_run() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-cancel-continue-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let mut store = open_test_session_store(&directory);
    let run = run_id("cancel-during-tool");
    let call = read_call(&run, call_id("cancel-during-tool"));
    let mut active = active_for(&run);
    let session = active.session.clone();
    store
        .initialize_session(
            &SessionCheckpoint::new(
                session.clone(),
                STORE_FORMAT_REVISION,
                0,
                Vec::new(),
                active.profile.clone(),
            )
            .unwrap(),
        )
        .unwrap();
    active.conversation = vec![
        ModelContextItem::user_text("read something").unwrap(),
        ModelContextItem::assistant_call("item-0", "prov-ref-0", call.clone()).unwrap(),
    ];
    store
        .append_source_items(&session, &run, &active.conversation)
        .unwrap();
    active.source_cursor = active.conversation.len();
    active.current = Some(current_call(&call, None));
    let read = Arc::new(ScriptedTool::new("host_read", None));
    let provider = Arc::new(ScriptedProvider::new(vec![stop_turn("continued")]));
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        provider,
        vec![ToolRegistration::read(read.clone())],
        ModelInstructions::default(),
        store,
    )
    .unwrap();
    test_rt().block_on(async {
        {
            let mut state = runtime.shared.state.lock().await;
            state.durable_sessions.insert(session.clone());
            state.active = Some(active);
        }
        assert!(matches!(
            runtime.on_executing(&run).await,
            Ok(RunState::RecordingResult)
        ));
        assert_eq!(
            runtime
                .cancel(CancelCommand {
                    request: RequestId::new("req-cancel-result").unwrap(),
                    run: run.clone(),
                })
                .await
                .reply(),
            CommandReply::Accepted
        );
        runtime
            .set_terminal(&run, RunOutcome::Cancelled, None)
            .await;
        assert!(matches!(
            runtime.on_recording(&run).await,
            Ok(RunState::Finished)
        ));
        runtime.finish_run(&run, RunOutcome::Cancelled, None).await;
        loop {
            let event = streams.control.recv().await.unwrap();
            if let EventPayload::RunFinished(finished) = event.payload() {
                assert_eq!(finished.outcome(), RunOutcome::Cancelled);
                assert_eq!(finished.persistence(), PersistenceState::Saved);
                break;
            }
        }
        assert!(!runtime.shared.store_uncertain.load(Ordering::SeqCst));
        let reply = runtime
            .submit(
                SubmitCommand::new(
                    RequestId::new("req-continue-after-cancel").unwrap(),
                    session.clone(),
                    "continue",
                    "cov-profile",
                )
                .unwrap(),
            )
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        loop {
            let event = streams.control.recv().await.unwrap();
            if let EventPayload::RunFinished(finished) = event.payload() {
                assert_eq!(finished.outcome(), RunOutcome::Completed);
                assert_eq!(finished.persistence(), PersistenceState::Saved);
                break;
            }
        }
    });
    assert_eq!(
        read.execution_count(),
        1,
        "continuation never replays the tool"
    );
    drop(runtime);
    let reopened = open_test_session_store(&directory);
    let records = reopened.load_source_records(&session, 0, 10).unwrap();
    assert_eq!(records.len(), 5);
    assert!(matches!(
        records[2].item(),
        ModelContextItem::ToolResult { .. }
    ));
    assert_eq!(
        records[3].item(),
        &ModelContextItem::user_text("continue").unwrap()
    );
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
