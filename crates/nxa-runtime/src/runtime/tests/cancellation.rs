use super::*;

#[tokio::test]
async fn authority_withdrawal_during_entry_gate_preserves_refusal() {
    use nxa_core::hooks::{HookOutcome, HookRegistration};

    let live = Arc::new(AtomicBool::new(true));
    let gate_live = Arc::clone(&live);
    let entered = Arc::new(tokio::sync::Notify::new());
    let gate_entered = Arc::clone(&entered);
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(FakeProvider::new(vec![FakeProvider::stop_turn("unused")])),
        Vec::new(),
    );
    let scoped = runtime
        .clone()
        .with_authority(move || gate_live.load(Ordering::SeqCst))
        .with_run_hooks(vec![RunHook {
            registration: HookRegistration::new("hold-run", HookPoint::BeforeRun, false, 5_000)
                .unwrap(),
            invoke: Arc::new(move |_, _, _, _| {
                let entered = Arc::clone(&gate_entered);
                Box::pin(async move {
                    entered.notify_one();
                    std::future::pending::<Result<HookOutcome, nxa_core::hooks::HookFailure>>()
                        .await
                })
            }),
        }])
        .unwrap();
    let command = SubmitCommand::new(
        RequestId::new("req-withdraw-gate").unwrap(),
        SessionId::new("sess-withdraw-gate").unwrap(),
        "hold",
        "test-profile",
    )
    .unwrap();
    let submitted = scoped.submit(command).await;
    assert_eq!(submitted.reply(), CommandReply::Accepted);
    let run = submitted.run().cloned().expect("run id");
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("entry gate reached");
    live.store(false, Ordering::SeqCst);
    let outcome = tokio::time::timeout(Duration::from_secs(2), runtime.wait_for_terminal(&run))
        .await
        .expect("authority withdrawal settles the pending gate");
    assert_eq!(outcome, Some(RunOutcome::Refused));
}
#[test]
fn cancel_under_output_is_responsive_and_honest() {
    let slow_tool = Arc::new(FakeTool::slow("host_read", Duration::from_millis(300)));
    let provider = Arc::new(FakeProvider::new(vec![
        FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"src"}"#)]),
        FakeProvider::stop_turn("done"),
    ]));
    let tools = vec![ToolRegistration::read(slow_tool.clone())];
    let (runtime, streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider,
        tools,
    );
    let mut bed = Bed {
        runtime,
        data: streams.data,
        control: streams.control,
        provider: Arc::new(FakeProvider::new(vec![])),
        read_tool: slow_tool.clone(),
        write_tool: Arc::new(FakeTool::succeeding("host_write", nxa_core::M0_REVISION)),
    };
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("cancel")).await;
        let run = submit.run().cloned().expect("run issued");
        tokio::time::sleep(Duration::from_millis(50)).await;
        let cancel = bed
            .runtime
            .cancel(CancelCommand {
                request: RequestId::new("req-cancel").expect("valid"),
                run: run.clone(),
            })
            .await;
        assert_eq!(cancel.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Cancelled);
        for started in tool_started_calls(&collected) {
            assert!(
                tool_finished_map(&collected).contains_key(&started),
                "every ToolStarted has an outcome"
            );
        }
        let late = bed
            .runtime
            .cancel(CancelCommand {
                request: RequestId::new("req-cancel-2").expect("valid"),
                run,
            })
            .await;
        assert_eq!(late.reply(), CommandReply::AlreadyFinalized);
    });
}
