use super::*;

#[test]
fn completion_hook_cannot_replenish_its_own_turn_budget() {
    use nxa_core::hooks::{HookOutcome, HookReason, HookRegistration};
    let mut bed = bed_with(
        (0..6)
            .map(|_| FakeProvider::stop_turn("reviewed"))
            .collect(),
        quick_config(),
        Duration::ZERO,
    );
    let hook = RunHook {
        registration: HookRegistration::with_default_timeout(
            "review",
            HookPoint::BeforeRunCompletion,
            true,
        )
        .unwrap(),
        invoke: Arc::new(|_, _, _, _| {
            Box::pin(async {
                Ok(HookOutcome::ContinueBounded {
                    turns: 1,
                    reason: HookReason::new("review").unwrap(),
                })
            })
        }),
    };
    test_rt().block_on(async {
        let runtime = bed.runtime.with_run_hooks(vec![hook]).unwrap();
        assert_eq!(
            runtime.submit(submit_cmd("review")).await.reply(),
            CommandReply::Accepted
        );
        let (_, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.provider.calls.load(Ordering::SeqCst), 5);
    });
}
#[test]
fn limit_exhaustion_maps_to_limit_reached() {
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 1;
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"a"}"#)]),
            FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"b"}"#)]),
        ],
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("limits")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::LimitReached);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 1);
        let terminal = collected
            .control
            .iter()
            .filter(|event| event.is_terminal())
            .count();
        assert_eq!(terminal, 1);
    });
}
#[test]
fn denied_calls_consume_the_per_run_call_budget() {
    let mut limits = Limits::m0_test();
    limits.max_tool_calls_per_run = 2;
    let write = |item: &str, reference: &str, path: &str| {
        CallCandidate::new(
            item,
            reference,
            "host_write",
            format!(r#"{{"path":"{path}"}}"#),
        )
        .expect("candidate builds")
    };
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![
                write("item-0", "prov-0", "a"),
                write("item-1", "prov-1", "b"),
            ]),
            FakeProvider::tool_turn(vec![write("item-2", "prov-2", "c")]),
        ],
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("denied-budget")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::LimitReached);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        let denied = collected
            .control
            .iter()
            .filter(|event| matches!(event.payload(), EventPayload::ToolFinished(_)))
            .count();
        assert_eq!(denied, 2, "each admitted denial consumes the run budget");
        assert_eq!(bed.provider.calls.load(Ordering::SeqCst), 2);
    });
}
#[test]
fn per_tool_timeout_records_unknown_without_rollback_claims() {
    let (blocked_tool, _entered, release) = BlockingTool::new();
    let blocked_tool = Arc::new(blocked_tool);
    let provider = Arc::new(FakeProvider::new(vec![FakeProvider::tool_turn(vec![
        candidate("host_read", r#"{"path":"src"}"#),
    ])]));
    let mut limits = Limits::m0_test();
    limits.per_tool_timeout = Duration::from_millis(50);
    let tools = vec![ToolRegistration::read(blocked_tool.clone())];
    let (runtime, streams) = Runtime::new(
        RuntimeConfig {
            limits,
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
        read_tool: Arc::new(FakeTool::succeeding("host_read", nxa_core::M0_REVISION)),
        write_tool: Arc::new(FakeTool::succeeding("host_write", nxa_core::M0_REVISION)),
    };
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("timeout")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let run = submit.run().cloned().expect("run issued");
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert!(finished.error().is_none());
        let outcomes = tool_finished_map(&collected);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("timeout recorded");
        assert_eq!(outcome.status(), ExecutionStatus::TimedOut);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);

        // Ownership is retained: a new run is Busy until the quarantined
        // worker actually terminates.
        let blocked = bed.runtime.submit(submit_cmd("quarantine")).await;
        assert_eq!(blocked.reply(), CommandReply::Busy);
        release
            .send(())
            .expect("release after cleanup grace expires");
        tokio::time::timeout(Duration::from_secs(1), async {
            while bed.runtime.has_unconfirmed_work().await {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("late worker terminates and clears quarantine");

        // Late evidence refines the retained snapshot without emitting a
        // duplicate ToolFinished event.
        let (reply, snapshot) = bed
            .runtime
            .get_snapshot(GetSnapshotCommand {
                request: RequestId::new("req-late-evidence").expect("valid"),
                run,
            })
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let snapshot = snapshot.expect("timed-out run keeps a snapshot");
        let late = snapshot
            .known_outcomes()
            .first()
            .expect("recorded outcome retained");
        assert_eq!(
            late.status,
            ExecutionStatus::Succeeded,
            "late observed effects are captured, not discarded"
        );
        assert_eq!(late.effect, EffectState::KnownApplied);
        assert_eq!(
            tool_finished_map(&collected).len(),
            1,
            "no duplicate outcome event"
        );

        let released = bed.runtime.submit(submit_cmd("after-quarantine")).await;
        assert_eq!(released.reply(), CommandReply::Accepted);
        let _ = collect_until_finished(&mut bed.data, &mut bed.control).await;
    });
}
