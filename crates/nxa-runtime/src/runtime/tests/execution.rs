use super::*;

// Run explicitly with --release --ignored --nocapture, without other load.
#[test]
#[ignore = "opt-in local dispatch measurement"]
fn measure_fake_tool_dispatch() {
    struct MeasuredTool {
        inner: FakeTool,
        samples: std::sync::mpsc::Sender<(RunId, CallId, StdInstant, StdInstant)>,
    }
    impl ToolPort for MeasuredTool {
        fn describe(&self) -> ToolSpec {
            self.inner.describe()
        }

        fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
            let start = StdInstant::now();
            let outcome = self.inner.execute(call, context);
            let end = StdInstant::now();
            self.samples
                .send((call.run().clone(), call.call().clone(), start, end))
                .unwrap();
            outcome
        }
    }

    const SAMPLES: usize = 16;
    let candidates = (0..SAMPLES)
        .map(|n| {
            CallCandidate::new(
                format!("item-{n}"),
                format!("ref-{n}"),
                "host_read",
                r#"{"path":"src"}"#,
            )
            .unwrap()
        })
        .collect();
    let provider = Arc::new(FakeProvider::new(vec![
        FakeProvider::tool_turn(candidates),
        FakeProvider::stop_turn("done"),
    ]));
    let (dispatch_tx, dispatch_rx) = std::sync::mpsc::channel();
    let (fake_tx, fake_rx) = std::sync::mpsc::channel();
    let tool = Arc::new(MeasuredTool {
        inner: FakeTool::succeeding("host_read", nxa_core::M0_REVISION),
        samples: fake_tx,
    });
    let mut config = quick_config();
    config.limits.max_tool_calls_per_run = SAMPLES as u32;
    let (runtime, mut streams) = Runtime::new(config, provider, vec![ToolRegistration::read(tool)]);
    *runtime.shared.dispatch_probe.lock().unwrap() = Some(dispatch_tx);
    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(submit_cmd("dispatch-measure")).await.reply(),
            CommandReply::Accepted
        );
        let (_, finished) = collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
    });
    let dispatch: Vec<_> = dispatch_rx.try_iter().collect();
    let fake: Vec<_> = fake_rx.try_iter().collect();
    assert_eq!(dispatch.len(), SAMPLES);
    assert_eq!(fake.len(), SAMPLES);
    for (index, ((run, call, submitted, entered), (fake_run, fake_call, start, end))) in
        dispatch.iter().zip(&fake).enumerate()
    {
        assert_eq!((run, call), (fake_run, fake_call));
        assert!(*submitted <= *entered && *entered <= *start && *start <= *end);
        println!(
            "sample={index} run={run:?} call={call:?} submit_to_worker_ns={} fake_execute_ns={}",
            entered.duration_since(*submitted).as_nanos(),
            end.duration_since(*start).as_nanos()
        );
    }
}
#[test]
fn development_automatic_writes_are_denied_in_read_only_runs() {
    let root = std::env::temp_dir();
    let mut config = quick_config();
    config.policy = Policy::development(&root).unwrap();
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate(
                "host_write",
                r#"{"path":"nxa-plan-write"}"#,
            )]),
            FakeProvider::stop_turn("done"),
        ],
        config,
        Duration::ZERO,
    );
    test_rt().block_on(async {
        bed.runtime
            .submit(submit_cmd("development-plan").with_read_only(true))
            .await;
        let (events, _) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        assert!(
            tool_finished_map(&events)
                .values()
                .all(|outcome| outcome.status() == ExecutionStatus::Denied)
        );
    });
}
#[cfg(feature = "container")]
#[test]
fn container_mode_preparation_failure_stops_before_the_provider() {
    struct UnreadyContainer(FakeTool);
    impl ToolPort for UnreadyContainer {
        fn describe(&self) -> ToolSpec {
            self.0.describe()
        }

        fn prepare_run_mode(&self, read_only: bool) -> Result<(), &'static str> {
            assert!(read_only);
            Err("previous container cleanup is uncertain")
        }

        fn execute(&self, _: &ToolCall, _: &ToolContext) -> ToolOutcome {
            panic!("failed container preparation must not dispatch tools");
        }
    }

    let provider = Arc::new(FakeProvider::new(vec![FakeProvider::stop_turn(
        "unexpected",
    )]));
    let mut config = quick_config();
    config.policy = Policy::container();
    let tool = UnreadyContainer(FakeTool::succeeding("host_list", nxa_core::M0_REVISION));
    let (runtime, mut streams) = Runtime::new(
        config,
        provider.clone(),
        vec![ToolRegistration::read(Arc::new(tool))],
    );
    test_rt().block_on(async {
        let response = runtime
            .submit(submit_cmd("container-plan").with_read_only(true))
            .await;
        assert_eq!(response.reply(), CommandReply::Accepted);
        let (_, finished) = collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Failed);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    });
}
#[test]
fn development_unresolvable_path_is_reported_without_terminating_the_run() {
    for has_approval_handler in [true, false] {
        let root = std::env::temp_dir();
        let missing = format!("nxa-missing-parent-{}/file.txt", std::process::id());
        assert!(!root.join(&missing).parent().unwrap().exists());
        let mut config = quick_config();
        config.policy = Policy::development(&root).unwrap();
        config.has_approval_handler = has_approval_handler;
        let mut bed = bed_with(
            vec![
                FakeProvider::tool_turn(vec![candidate(
                    "host_write",
                    &format!(r#"{{"path":"{missing}"}}"#),
                )]),
                FakeProvider::stop_turn("The parent directory does not exist."),
            ],
            config,
            Duration::ZERO,
        );
        test_rt().block_on(async {
            bed.runtime.submit(submit_cmd("missing-parent")).await;
            let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
            assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
            assert_eq!(bed.provider.calls.load(Ordering::SeqCst), 2);
            let outcomes = tool_finished_map(&events);
            assert_eq!(outcomes.len(), 1);
            let outcome = outcomes.values().next().unwrap();
            assert_eq!(outcome.status(), ExecutionStatus::Denied);
            assert_eq!(outcome.effect(), EffectState::NotStarted);
            assert_eq!(outcome.content(), "parent directory does not exist");
            assert!(!events.control.iter().any(|event| matches!(
                event.payload(),
                EventPayload::ApprovalRequired(_) | EventPayload::ToolStarted(_)
            )));
        });
    }
}
#[test]
fn partial_call_deltas_never_execute_and_reject_the_turn() {
    // Protocol normative rule: a turn whose declared argument progress
    // never reaches a complete candidate cannot end in `Stop` success.
    let mut bed = bed_with(
        vec![FakeProvider::partial_only_turn()],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let reply = bed.runtime.submit(submit_cmd("partial")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Failed);
        assert!(tool_started_calls(&collected).is_empty());
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 0);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
    });
}
#[test]
fn automatic_tool_started_identifies_the_tool_and_only_publishes_safe_arguments() {
    for (args, preview) in [
        (r#"{"path":"src"}"#, Some(r#"host_read {"path":"src"}"#)),
        (r#"{"path":"api_key=hidden"}"#, None),
    ] {
        let mut bed = bed_with(
            vec![
                FakeProvider::tool_turn(vec![candidate("host_read", args)]),
                FakeProvider::stop_turn("done"),
            ],
            quick_config(),
            Duration::ZERO,
        );
        test_rt().block_on(async {
            let reply = bed.runtime.submit(submit_cmd("automatic-preview")).await;
            assert_eq!(reply.reply(), CommandReply::Accepted);
            let (collected, finished) =
                collect_until_finished(&mut bed.data, &mut bed.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
            let info = collected
                .control
                .iter()
                .find_map(|event| match event.payload() {
                    EventPayload::ToolStarted(info) => Some(info),
                    _ => None,
                })
                .unwrap();
            assert_eq!(info.tool.name(), "host_read");
            assert_eq!(info.args_preview.as_deref(), preview);
            assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 1);
        });
    }
}
#[test]
fn changed_args_binding_fails_dispatch_check() {
    let args = nxa_core::NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid");
    let changed = nxa_core::NormalizedArgs::new(r#"{"path":"other"}"#).expect("valid");
    let run = RunId::new("run-1").expect("valid");
    let call = CallId::new("c1-0").expect("valid");
    let tool = ToolId::new("host_write", nxa_core::M0_REVISION).expect("valid");
    let binding = ApprovalBinding::new(
        ApprovalId::new("a1-0").expect("valid"),
        run.clone(),
        call.clone(),
        tool.clone(),
        args,
        ApprovedScope::new("m0-test-grant").expect("valid"),
        Duration::from_secs(120),
        nxa_core::M0_REVISION,
    );
    let error = binding
        .check_valid_for_dispatch(
            &run,
            &call,
            &tool,
            &changed,
            nxa_core::M0_REVISION,
            Duration::from_secs(1),
        )
        .unwrap_err();
    assert_eq!(error.category(), ErrorCategory::PermissionDenied);
}
#[test]
fn headless_mutation_without_handler_is_denied_not_started() {
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate("host_write", r#"{"path":"src"}"#)]),
            FakeProvider::stop_turn("done"),
        ],
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("headless")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert!(tool_started_calls(&collected).is_empty());
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        let approvals = collected
            .control
            .iter()
            .filter(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
            .count();
        assert_eq!(approvals, 0);
        let outcomes = tool_finished_map(&collected);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("denial recorded");
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert_eq!(outcome.evidence(), Evidence::HostObserved);
    });
}
#[test]
fn tool_panic_records_unknown_and_keeps_the_terminal_honest() {
    let provider = Arc::new(FakeProvider::new(vec![
        FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"src"}"#)]),
        FakeProvider::stop_turn("done"),
    ]));
    let tools = vec![ToolRegistration::read(Arc::new(PanicTool::new(
        "host_read",
    )))];
    let (runtime, streams) = Runtime::new(quick_config(), provider, tools);
    let mut data = streams.data;
    let mut control = streams.control;
    let rt = test_rt();
    rt.block_on(async {
        let submit = runtime.submit(submit_cmd("tool-panic")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        let outcomes = tool_finished_map(&collected);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("panic recorded");
        assert_eq!(outcome.status(), ExecutionStatus::Failed);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
    });
}
