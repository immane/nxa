use super::*;

#[test]
fn active_tool_run_exceeds_256_source_items_with_bounded_paired_context() {
    for bound in [256, 8192] {
        let mut script = Vec::new();
        for turn in 0..10 {
            script.push(FakeProvider::tool_turn(
                (0..16)
                    .map(|n| {
                        CallCandidate::new(
                            format!("item-{n}"),
                            format!("ref-{turn}-{n}"),
                            "host_read",
                            r#"{"path":"src"}"#,
                        )
                        .expect("candidate")
                    })
                    .collect(),
            ));
        }
        script.push(FakeProvider::stop_turn("done"));
        let provider = Arc::new(ContextCheckingProvider {
            inner: FakeProvider::new(script),
            bound,
            largest: AtomicUsize::new(0),
        });
        let tool = Arc::new(FakeTool::succeeding("host_read", nxa_core::M0_REVISION));
        let mut config = quick_config();
        config.limits.max_model_turns_per_run = 11;
        config.limits.max_tool_calls_per_run = 160;
        config.limits.retained_context_items = bound;
        let (runtime, mut streams) = Runtime::new(
            config,
            provider.clone(),
            vec![ToolRegistration::read(tool.clone())],
        );
        test_rt().block_on(async {
            assert_eq!(
                runtime.submit(submit_cmd("long-context")).await.reply(),
                CommandReply::Accepted
            );
            let (_, finished) =
                collect_until_finished(&mut streams.data, &mut streams.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
            assert_eq!(tool.executed.load(Ordering::SeqCst), 160);
            assert_eq!(provider.inner.calls.load(Ordering::SeqCst), 11);
            let state = runtime.shared.state.lock().await;
            let retained = &state
                .history
                .back()
                .expect("completed context retained")
                .items;
            assert!(retained.len() <= bound);
            assert!(conversation_bytes(retained) <= nxa_core::MAX_CONVERSATION_BYTES);
        });
        if bound > 256 {
            assert_eq!(
                provider.largest.load(Ordering::SeqCst),
                321,
                "representation is not clamped to the M0 default"
            );
        } else {
            assert!(provider.largest.load(Ordering::SeqCst) <= 256);
        }
    }
}
#[test]
fn final_answer_completes_even_when_it_cannot_be_retained_in_context() {
    let provider = Arc::new(FakeProvider::new(vec![FakeProvider::stop_turn("answer")]));
    let mut config = quick_config();
    config.limits.retained_context_items = 1;
    let (runtime, mut streams) = Runtime::new(config, provider, Vec::new());
    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(submit_cmd("task")).await.reply(),
            CommandReply::Accepted
        );
        let (_, finished) = collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert!(finished.error().is_none());
        let state = runtime.shared.state.lock().await;
        assert!(
            state.history.is_empty(),
            "oversized completed history is not retained"
        );
    });
}
#[test]
fn host_instructions_are_fixed_and_sent_on_every_model_turn() {
    struct InstructionProvider {
        seen: AtomicUsize,
        expected: ModelInstructions,
    }
    impl ProviderPort for InstructionProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            FakeProvider::new(vec![]).capabilities()
        }

        fn stream(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
            assert_eq!(request.instructions(), &self.expected);
            if self.seen.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                FakeProvider::tool_turn(vec![
                    CallCandidate::new("item-0", "ref-0", "host_read", r#"{"path":"src/main.rs"}"#)
                        .unwrap(),
                ])
            } else {
                FakeProvider::stop_turn("done")
            }
        }
    }
    test_rt().block_on(async {
        let instructions = ModelInstructions::new("host rule", "workspace fact").unwrap();
        let provider = Arc::new(InstructionProvider {
            seen: AtomicUsize::new(0),
            expected: instructions.clone(),
        });
        let (runtime, mut streams) = Runtime::try_new_with_instructions(
            quick_config(),
            provider.clone(),
            vec![ToolRegistration::read(Arc::new(FakeTool::succeeding(
                "host_read",
                nxa_core::M0_REVISION,
            )))],
            instructions,
        )
        .unwrap();
        for tag in ["first", "second"] {
            runtime.submit(submit_cmd(tag)).await;
            let (_, finished) =
                collect_until_finished(&mut streams.data, &mut streams.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
        }
        assert_eq!(provider.seen.load(Ordering::SeqCst), 4);
    });
}
#[test]
fn terminal_events_are_unique_with_contiguous_sequences() {
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"src"}"#)]),
            FakeProvider::stop_turn("done"),
        ],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("terminal")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        let mut all: Vec<&RunEvent> = collected
            .data
            .iter()
            .chain(collected.control.iter())
            .collect();
        all.sort_by_key(|event| event.seq());
        let seqs: Vec<EventSequence> = all.iter().map(|event| event.seq()).collect();
        for (index, seq) in seqs.iter().enumerate() {
            assert_eq!(*seq, index as EventSequence);
        }
        let started = all
            .iter()
            .filter(|event| matches!(event.payload(), EventPayload::RunStarted { .. }))
            .count();
        let terminal = all.iter().filter(|event| event.is_terminal()).count();
        assert_eq!(started, 1);
        assert_eq!(terminal, 1);
        assert_eq!(all.first().expect("events").seq(), 0);
        assert!(matches!(
            all.first().expect("events").payload(),
            EventPayload::RunStarted { .. }
        ));
        assert!(all.last().expect("events").is_terminal());
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 1);
    });
}
#[test]
fn control_saturation_buffers_terminal_until_the_consumer_resumes() {
    let provider = Arc::new(FakeProvider::new(vec![]));
    let tools = Vec::new();
    let (runtime, mut streams) = Runtime::new(quick_config(), provider, tools);
    let rt = test_rt();
    rt.block_on(async {
        let session = SessionId::new("sess-1").expect("valid");
        let run = RunId::new("r-test-1").expect("valid");
        let usage = Usage::new(None, None, nxa_core::UsageFinality::Provisional);
        for seq in 0..CONTROL_CAPACITY as u64 {
            let event = RunEvent::new(
                session.clone(),
                run.clone(),
                seq,
                EventPayload::UsageUpdated(usage),
            );
            assert_eq!(
                deliver_control(&runtime.shared, event),
                ControlOutcome::Sent,
                "capacity is available before saturation"
            );
        }
        let terminal = RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
            .expect("terminal builds");
        let event = RunEvent::new(
            session.clone(),
            run.clone(),
            CONTROL_CAPACITY as u64,
            EventPayload::RunFinished(terminal),
        );
        assert_eq!(
            deliver_control(&runtime.shared, event),
            ControlOutcome::Buffered,
            "a saturated control channel retains the required terminal"
        );

        // The committed outbox holds ownership: no new run starts.
        let busy = runtime.submit(submit_cmd("saturated")).await;
        assert_eq!(busy.reply(), CommandReply::Busy);

        // The consumer resumes and receives every event in order,
        // including exactly one terminal.
        let mut received = Vec::new();
        while received.len() < CONTROL_CAPACITY + 1 {
            let event = tokio::time::timeout(Duration::from_secs(5), streams.control.recv())
                .await
                .expect("buffered event arrives promptly")
                .expect("control channel stays open");
            received.push(event);
        }
        for (index, event) in received.iter().enumerate() {
            assert_eq!(
                event.seq(),
                index as u64,
                "delivered sequences stay contiguous"
            );
        }
        assert_eq!(
            received.iter().filter(|event| event.is_terminal()).count(),
            1,
            "exactly one terminal is delivered after resume"
        );
    });
}
#[test]
fn control_outbox_exhaustion_still_reserves_and_delivers_terminal() {
    let provider = Arc::new(FakeProvider::new(vec![FakeProvider::stop_turn(
        "recovered",
    )]));
    let (runtime, mut streams) = Runtime::new(quick_config(), provider.clone(), Vec::new());
    let rt = test_rt();
    rt.block_on(async {
        let session = SessionId::new("sess-outbox-limit").expect("valid");
        let run = RunId::new("run-outbox-limit").expect("valid");
        let usage = Usage::new(Some(1), Some(1), UsageFinality::Provisional);
        for seq in 0..CONTROL_CAPACITY as u64 {
            let event = RunEvent::new(
                session.clone(),
                run.clone(),
                seq,
                EventPayload::UsageUpdated(usage),
            );
            assert_eq!(
                deliver_control(&runtime.shared, event),
                ControlOutcome::Sent
            );
        }
        let mut expected_bytes = 0;
        for seq in
            CONTROL_CAPACITY as u64..(CONTROL_CAPACITY + CONTROL_OUTBOX_EVENT_LIMIT - 1) as u64
        {
            let event = RunEvent::new(
                session.clone(),
                run.clone(),
                seq,
                EventPayload::UsageUpdated(usage),
            );
            expected_bytes += control_event_bytes(&event);
            assert_eq!(
                deliver_control(&runtime.shared, event),
                ControlOutcome::Buffered
            );
            assert_eq!(
                runtime.shared.outbox_bytes.load(Ordering::SeqCst),
                expected_bytes
            );
            assert!(expected_bytes <= CONTROL_OUTBOX_BYTE_LIMIT);
        }
        let terminal_seq = (CONTROL_CAPACITY + CONTROL_OUTBOX_EVENT_LIMIT - 1) as u64;
        let excess = RunEvent::new(
            session.clone(),
            run.clone(),
            terminal_seq,
            EventPayload::UsageUpdated(usage),
        );
        assert_eq!(
            deliver_control(&runtime.shared, excess),
            ControlOutcome::Exhausted
        );
        assert!(runtime.shared.control_exhausted.load(Ordering::SeqCst));
        assert!(!runtime.shared.control_closed.load(Ordering::SeqCst));

        let terminal =
            RunFinished::new(RunOutcome::LimitReached, PersistenceState::Ephemeral, None)
                .expect("terminal builds");
        let event = RunEvent::new(
            session,
            run,
            terminal_seq,
            EventPayload::RunFinished(terminal),
        );
        expected_bytes += control_event_bytes(&event);
        assert_eq!(
            deliver_control(&runtime.shared, event),
            ControlOutcome::Buffered
        );
        assert_eq!(
            runtime.shared.outbox_events.load(Ordering::SeqCst),
            CONTROL_OUTBOX_EVENT_LIMIT
        );
        assert_eq!(
            runtime.shared.outbox_bytes.load(Ordering::SeqCst),
            expected_bytes
        );
        assert!(expected_bytes <= CONTROL_OUTBOX_BYTE_LIMIT);

        let mut received = Vec::new();
        let total = CONTROL_CAPACITY + CONTROL_OUTBOX_EVENT_LIMIT;
        while received.len() < total {
            received.push(
                tokio::time::timeout(Duration::from_secs(5), streams.control.recv())
                    .await
                    .expect("outbox event arrives")
                    .expect("control remains open on capacity exhaustion"),
            );
        }
        assert_eq!(received.len(), total);
        assert!(received.last().is_some_and(RunEvent::is_terminal));
        assert!(
            received
                .windows(2)
                .all(|pair| pair[0].seq() + 1 == pair[1].seq())
        );

        let accepted = runtime.submit(submit_cmd("after-outbox-exhaustion")).await;
        assert_eq!(accepted.reply(), CommandReply::Accepted);
        assert!(!runtime.shared.control_exhausted.load(Ordering::SeqCst));
        let (_, next_finished) =
            collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(next_finished.outcome(), RunOutcome::Completed);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    });
}
#[test]
fn control_byte_exhaustion_is_visible_in_finalized_run_snapshot() {
    let (provider, entered, release) = BlockingProvider::new();
    let (runtime, mut streams) = Runtime::new(quick_config(), Arc::new(provider), Vec::new());
    test_rt().block_on(async {
        let reply = runtime.submit(submit_cmd("byte-pressure")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let run = reply.run().cloned().expect("accepted run");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if entered.try_recv().is_ok() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("provider entered");

        // Inject valid control payloads into the live run while its provider
        // is paused. This is transport pressure, not real tool execution.
        let outcome = ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            "x".repeat(Limits::M0_TEST_TOOL_OUTPUT_BYTES),
            false,
        )
        .expect("bounded outcome");
        let mut buffered = 0;
        loop {
            let mut state = runtime.shared.state.lock().await;
            let active = state.active.as_mut().expect("run is active");
            let result = emit_control(
                &runtime.shared,
                active,
                &run,
                EventPayload::ToolFinished(ToolFinishedInfo {
                    call: CallId::new("synthetic-pressure").expect("valid"),
                    outcome: outcome.clone(),
                }),
            );
            apply_control_outcome(active, result);
            match result {
                ControlOutcome::Sent | ControlOutcome::Buffered => buffered += 1,
                ControlOutcome::Exhausted => break,
                ControlOutcome::Closed => panic!("control channel unexpectedly closed"),
            }
            assert!(buffered < CONTROL_OUTBOX_EVENT_LIMIT);
        }
        assert!(
            runtime.shared.outbox_events.load(Ordering::SeqCst) < CONTROL_OUTBOX_EVENT_LIMIT - 1
        );
        release.send(()).expect("release provider");
        let (_, finished) = collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(finished.outcome(), RunOutcome::LimitReached);
        let (reply, snapshot) = runtime
            .get_snapshot(GetSnapshotCommand {
                request: RequestId::new("req-byte-snapshot").expect("valid"),
                run,
            })
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let snapshot = snapshot.expect("finalized snapshot");
        assert_eq!(
            snapshot.lifecycle(),
            RunLifecycle::Finalized(RunOutcome::LimitReached)
        );
        assert!(snapshot.is_content_truncated());
    });
}
#[test]
fn control_outbox_byte_exhaustion_preserves_terminal_reserve() {
    let (runtime, mut streams) = Runtime::new(
        quick_config(),
        Arc::new(FakeProvider::new(vec![])),
        Vec::new(),
    );
    test_rt().block_on(async {
        let session = SessionId::new("sess-byte-limit").expect("valid");
        let run = RunId::new("run-byte-limit").expect("valid");
        let usage = Usage::new(Some(1), Some(1), UsageFinality::Provisional);
        for seq in 0..CONTROL_CAPACITY as u64 {
            let event = RunEvent::new(
                session.clone(),
                run.clone(),
                seq,
                EventPayload::UsageUpdated(usage),
            );
            assert_eq!(
                deliver_control(&runtime.shared, event),
                ControlOutcome::Sent
            );
        }
        let outcome = ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            "x".repeat(Limits::M0_TEST_TOOL_OUTPUT_BYTES),
            false,
        )
        .expect("bounded outcome");
        let mut count = 0;
        let mut bytes = 0;
        loop {
            let event = RunEvent::new(
                session.clone(),
                run.clone(),
                (CONTROL_CAPACITY + count) as u64,
                EventPayload::ToolFinished(ToolFinishedInfo {
                    call: CallId::new("call-byte-limit").expect("valid"),
                    outcome: outcome.clone(),
                }),
            );
            let size = control_event_bytes(&event);
            match deliver_control(&runtime.shared, event) {
                ControlOutcome::Buffered => {
                    count += 1;
                    bytes += size;
                    assert_eq!(runtime.shared.outbox_bytes.load(Ordering::SeqCst), bytes);
                    assert!(
                        bytes <= CONTROL_OUTBOX_BYTE_LIMIT - CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES
                    );
                }
                ControlOutcome::Exhausted => {
                    assert!(
                        bytes + size
                            > CONTROL_OUTBOX_BYTE_LIMIT - CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES
                    );
                    break;
                }
                other => panic!("unexpected delivery outcome: {other:?}"),
            }
        }
        assert!(count > 0 && count < CONTROL_OUTBOX_EVENT_LIMIT - 1);
        let terminal =
            RunFinished::new(RunOutcome::LimitReached, PersistenceState::Ephemeral, None)
                .expect("terminal builds");
        let event = RunEvent::new(
            session,
            run,
            (CONTROL_CAPACITY + count) as u64,
            EventPayload::RunFinished(terminal),
        );
        bytes += control_event_bytes(&event);
        assert_eq!(
            deliver_control(&runtime.shared, event),
            ControlOutcome::Buffered
        );
        assert_eq!(runtime.shared.outbox_bytes.load(Ordering::SeqCst), bytes);
        assert!(bytes <= CONTROL_OUTBOX_BYTE_LIMIT);
        for index in 0..CONTROL_CAPACITY + count + 1 {
            let event = tokio::time::timeout(Duration::from_secs(5), streams.control.recv())
                .await
                .expect("event arrives")
                .expect("channel remains open");
            assert_eq!(event.seq(), index as u64);
            assert_eq!(event.is_terminal(), index == CONTROL_CAPACITY + count);
        }
    });
}
#[test]
fn terminal_final_usage_merges_missing_counters_without_downgrade() {
    let final_usage = Usage::new(Some(10), Some(8), nxa_core::UsageFinality::Final);
    let terminal = nxa_core::TurnFinished::new(
        FinishReason::Stop,
        Usage::new(Some(10), None, nxa_core::UsageFinality::Final),
        None,
    );
    let mut bed = bed_with(
        vec![vec![
            ProviderEvent::Usage(final_usage),
            ProviderEvent::TurnFinished(terminal),
        ]],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let reply = bed.runtime.submit(submit_cmd("usage-merge")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        let usages: Vec<Usage> = collected
            .control
            .iter()
            .filter_map(|event| match event.payload() {
                EventPayload::UsageUpdated(usage) => Some(*usage),
                _ => None,
            })
            .collect();
        assert_eq!(
            usages.len(),
            1,
            "a missing terminal counter retains the last final value instead of downgrading"
        );
        assert_eq!(usages[0], final_usage);
    });
}
#[test]
fn provider_failure_after_usage_order_violation_keeps_provider_error() {
    let failed = ProviderEvent::Failed(
        AgentError::new(
            ErrorCategory::Timeout,
            "provider timed out",
            RetryGuidance::DoNotRetry,
        )
        .expect("error builds"),
    );
    let mut bed = bed_with(
        vec![vec![
            ProviderEvent::Usage(Usage::new(
                Some(10),
                Some(8),
                nxa_core::UsageFinality::Final,
            )),
            ProviderEvent::Usage(Usage::new(
                Some(11),
                Some(9),
                nxa_core::UsageFinality::Provisional,
            )),
            failed,
        ]],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let reply = bed
            .runtime
            .submit(submit_cmd("failed-provider-error"))
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (_, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Failed);
        assert_eq!(
            finished.error().expect("typed failure retained").category(),
            ErrorCategory::Timeout,
            "the provider's original typed failure stays primary"
        );
    });
}
