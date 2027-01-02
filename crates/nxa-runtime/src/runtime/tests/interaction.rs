use super::*;

#[test]
fn required_hook_failure_before_dispatch_and_after_result_has_distinct_effects() {
    use nxa_core::hooks::{HookFailure, HookRegistration};
    for (point, tool, executed) in [
        (HookPoint::AfterTurnResult, "host_read", 0),
        (HookPoint::BeforeToolExecution, "host_read", 0),
        (HookPoint::BeforeFileMutation, "host_write", 0),
        (HookPoint::AfterToolExecution, "host_read", 1),
    ] {
        let mut bed = bed_with(
            vec![
                FakeProvider::tool_turn(vec![candidate(tool, r#"{"path":"src"}"#)]),
                FakeProvider::stop_turn("done"),
            ],
            quick_config(),
            Duration::ZERO,
        );
        let hook = RunHook {
            registration: HookRegistration::with_default_timeout("review", point, true).unwrap(),
            invoke: Arc::new(move |_, _, _, review| {
                if point == HookPoint::AfterToolExecution {
                    assert!(matches!(
                        review,
                        HookReview::Tool {
                            status: ExecutionStatus::Succeeded,
                            ..
                        }
                    ));
                }
                Box::pin(async { Err(HookFailure::Disconnected) })
            }),
        };
        let (reports, received) = std::sync::mpsc::sync_channel(1);
        let runtime = bed
            .runtime
            .with_run_hooks(vec![hook])
            .unwrap()
            .with_hook_reports(reports);
        test_rt().block_on(async {
            let reply = runtime.submit(submit_cmd("review")).await;
            assert_eq!(reply.reply(), CommandReply::Accepted);
            let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Refused);
            assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), executed);
            assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
            assert_eq!(tool_started_calls(&events).len(), executed);
            assert_eq!(tool_finished_map(&events).len(), executed);
            let report = received.try_recv().expect("hook failure report");
            assert_eq!(report.point, point);
            assert_eq!(report.run, *reply.run().unwrap());
            assert!(matches!(
                report.gate,
                nxa_core::hooks::HookGate::Deny { .. }
            ));
            assert_eq!(
                report.diagnostics,
                [nxa_core::hooks::HookDiagnostic::HookFailed { required: true }]
            );
        });
    }
}
#[test]
fn control_terminal_never_bypasses_queued_or_in_flight_events() {
    let rt = test_rt();
    rt.block_on(async {
        for in_flight in [false, true] {
            let provider = Arc::new(FakeProvider::new(vec![]));
            let (runtime, mut streams) = Runtime::new(quick_config(), provider, Vec::new());
            let session = SessionId::new("sess-control-order").expect("valid");
            let run = RunId::new("run-control-order").expect("valid");
            for seq in 0..=CONTROL_CAPACITY as u64 {
                let event = RunEvent::new(
                    session.clone(),
                    run.clone(),
                    seq,
                    EventPayload::UsageUpdated(Usage::new(
                        Some(seq),
                        None,
                        UsageFinality::Provisional,
                    )),
                );
                assert_eq!(
                    deliver_control(&runtime.shared, event),
                    if seq < CONTROL_CAPACITY as u64 {
                        ControlOutcome::Sent
                    } else {
                        ControlOutcome::Buffered
                    }
                );
            }
            if in_flight {
                tokio::task::yield_now().await;
                assert!(runtime.shared.outbox.lock().expect("readable").is_empty());
                assert_eq!(runtime.shared.outbox_events.load(Ordering::SeqCst), 1);
                assert_eq!(
                    runtime
                        .submit(submit_cmd("in-flight-control"))
                        .await
                        .reply(),
                    CommandReply::Busy
                );
            }
            let mut received = Vec::new();
            for _ in 0..CONTROL_CAPACITY {
                received.push(streams.control.try_recv().expect("channel event"));
            }
            let terminal =
                RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                    .expect("valid terminal");
            let event = RunEvent::new(
                session,
                run,
                CONTROL_CAPACITY as u64 + 1,
                EventPayload::RunFinished(terminal),
            );
            assert_eq!(
                deliver_control(&runtime.shared, event),
                ControlOutcome::Buffered
            );
            for _ in 0..2 {
                received.push(
                    tokio::time::timeout(Duration::from_secs(5), streams.control.recv())
                        .await
                        .expect("event arrives")
                        .expect("control open"),
                );
            }
            assert!(
                received
                    .windows(2)
                    .all(|pair| pair[0].seq() + 1 == pair[1].seq())
            );
            assert!(received.last().expect("terminal").is_terminal());
        }
    });
}
