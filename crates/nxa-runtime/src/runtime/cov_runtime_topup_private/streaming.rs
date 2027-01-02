use super::*;

#[test]
fn discarded_response_marker_follows_all_text_and_precedes_replacement_request() {
    struct Provider {
        inner: ScriptedProvider,
        incremental: bool,
    }
    impl ProviderPort for Provider {
        fn capabilities(&self) -> ProviderCapabilities {
            self.inner.capabilities()
        }

        fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
            self.inner.stream(request, context)
        }

        fn supports_incremental_streaming(&self) -> bool {
            self.incremental
        }

        fn stream_with_sink(
            &self,
            request: &ModelRequest,
            context: &ProviderContext,
            sink: &(dyn Fn(ProviderEvent) + Send + Sync),
        ) -> Vec<ProviderEvent> {
            let events = self.stream(request, context);
            for event in &events {
                if matches!(event, ProviderEvent::TextDelta { .. }) {
                    sink(event.clone());
                }
            }
            events
        }
    }

    let failures = [
        ("transport interrupted", RetryGuidance::RetryAfterBackoff),
        (
            "provider reply tool call is missing an id",
            RetryGuidance::SafeToRetry,
        ),
    ]
    .map(|(message, retry)| {
        ProviderEvent::Failed(AgentError::new(ErrorCategory::Protocol, message, retry).unwrap())
    });
    let finishes = [FinishReason::Incomplete, FinishReason::OutputLimit].map(|reason| {
        ProviderEvent::TurnFinished(TurnFinished::new(
            reason,
            Usage::new(None, None, UsageFinality::Final),
            None,
        ))
    });
    for incremental in [false, true] {
        for terminal in failures.iter().chain(&finishes).cloned() {
            let provider = Arc::new(Provider {
                inner: ScriptedProvider::new(vec![
                    vec![
                        ProviderEvent::TextDelta {
                            item_key: "partial".into(),
                            text: "first ".into(),
                        },
                        ProviderEvent::TextDelta {
                            item_key: "partial".into(),
                            text: "last".into(),
                        },
                        terminal,
                    ],
                    stop_turn("replacement"),
                ]),
                incremental,
            });
            let (runtime, mut streams) = Runtime::new(
                RuntimeConfig {
                    limits: Limits::m0_test(),
                    policy: Policy::m0_test(),
                    has_approval_handler: false,
                },
                provider,
                Vec::new(),
            );
            let run = run_id("discard-order");
            test_rt().block_on(async {
                runtime.shared.state.lock().await.active = Some(active_for(&run));
                assert!(matches!(
                    runtime.on_calling_model(&run).await,
                    Ok(RunState::CallingModel)
                ));
                assert_eq!(
                    runtime
                        .on_calling_model(&run)
                        .await
                        .expect_err("completed")
                        .outcome,
                    RunOutcome::Completed
                );
            });
            let mut events = Vec::new();
            while let Ok(event) = streams.control.try_recv() {
                events.push(event);
            }
            while let Ok(event) = streams.data.try_recv() {
                events.push(event);
            }
            events.sort_by_key(RunEvent::seq);
            let discarded_turn = events
                .iter()
                .find_map(|event| match event.payload() {
                    EventPayload::ModelResponseDiscarded { turn, .. } => Some(turn.clone()),
                    _ => None,
                })
                .expect("discard marker");
            let marker = events
                .iter()
                .position(|event| {
                    matches!(event.payload(), EventPayload::ModelResponseDiscarded { .. })
                })
                .unwrap();
            let mut text = String::new();
            for (index, event) in events.iter().enumerate() {
                if let EventPayload::AssistantTextDelta(fragment) = event.payload()
                    && fragment.turn == discarded_turn
                {
                    assert!(index < marker, "discarded text must precede its marker");
                    text.push_str(&fragment.text);
                }
            }
            assert_eq!(text, "first last");
            let replacement = events.iter().position(|event| matches!(event.payload(), EventPayload::ModelRequestStarted { turn, .. } if *turn != discarded_turn)).expect("replacement request");
            assert!(marker < replacement);
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(
                        event.payload(),
                        EventPayload::ModelResponseDiscarded { .. }
                    ))
                    .count(),
                1
            );
        }
    }
}
#[test]
fn streamed_projection_echo_is_not_displayed_or_committed() {
    test_rt().block_on(async {
        let mut bed = make_bed(Limits::m0_test(), true, vec![], None, None);
        let run = run_id("echo");
        let turn = turn_id("echo");
        let mut active = active_for(&run);
        active
            .conversation
            .push(ModelContextItem::user_text("save the results").unwrap());
        let records = ["first", "second"].map(|s| format!("{}{s}", nxa_context::EVIDENCE_LABEL));
        for text in &records {
            active.conversation.push(
                ModelContextItem::assistant_text(nxa_context::EVIDENCE_KEY, text.clone()).unwrap(),
            );
        }
        active.derived_memory = Some("previous task".into());
        let echo = records.join("\n");
        assert!(projection_echo(
            &active,
            &format!("{}previous task\n{echo}", nxa_context::MEMORY_LABEL)
        ));
        assert!(!projection_echo(
            &active,
            &format!("{echo}\nActual explanation.")
        ));
        let original = active.conversation.clone();
        install(&bed, active).await;
        let mut prefix = StreamedPrefix::default();
        for fragment in [&echo[..3], &echo[3..]] {
            bed.runtime
                .publish_provisional(&run, &turn, stop_turn(fragment)[0].clone(), &mut prefix)
                .await;
        }
        let terminal = bed
            .runtime
            .ingest_model_batch(&run, &turn, stop_turn(&echo), &mut prefix)
            .await
            .expect_err("echo rejected");
        assert_eq!(terminal.outcome, RunOutcome::Failed);
        assert_eq!(terminal.error.unwrap().category(), ErrorCategory::Protocol);
        assert_eq!(
            inspect(&bed, |active| active.conversation.clone()).await,
            Some(original)
        );
        assert!(bed.data.try_recv().is_err());
    });
}
#[test]
fn ordinary_stream_diverging_from_projection_label_is_delivered_once() {
    test_rt().block_on(async {
        let mut bed = make_bed(Limits::m0_test(), true, vec![], None, None);
        let run = run_id("ordinary");
        let turn = turn_id("ordinary");
        install(&bed, active_for(&run)).await;
        let mut prefix = StreamedPrefix::default();
        for fragment in ["nxa ", "is ready"] {
            bed.runtime
                .publish_provisional(&run, &turn, stop_turn(fragment)[0].clone(), &mut prefix)
                .await;
        }
        let terminal = bed
            .runtime
            .ingest_model_batch(&run, &turn, stop_turn("nxa is ready."), &mut prefix)
            .await
            .expect_err("completed");
        assert_eq!(terminal.outcome, RunOutcome::Completed);
        let mut visible = String::new();
        while let Ok(event) = bed.data.try_recv() {
            if let EventPayload::AssistantTextDelta(fragment) = event.payload() {
                visible.push_str(&fragment.text);
            }
        }
        assert_eq!(visible, "nxa is ready.");
    });
}
#[test]
fn emit_control_refuses_a_run_it_does_not_own() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let live = run_id("emit-live");
    let stale = run_id("emit-stale");
    let rt = test_rt();
    rt.block_on(async {
        install(&bed, active_for(&live)).await;
        let mut state = bed.shared.state.lock().await;
        let mut active = state
            .active
            .take()
            .expect("the run is retained while the emit is attempted");
        let outcome = emit_control(&bed.shared, &mut active, &stale, started_payload());
        assert_eq!(
            outcome,
            ControlOutcome::Closed,
            "an emit for another run is refused, never published"
        );
        assert_eq!(active.next_seq, 0, "a refused emit consumes no sequence");
        assert!(active.last_seq.is_none());
        assert!(
            !active.data_dropped,
            "a refused emit is not reported as dropped presentation traffic"
        );
        state.active = Some(active);
        drop(state);
        assert!(bed.control.try_recv().is_err());
    });
}
#[test]
fn a_vanished_control_consumer_retires_the_undeliverable_event() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("outbox");
    let rt = test_rt();
    rt.block_on(async {
        install(&bed, active_for(&run)).await;
        // Saturate the bounded control channel through the production
        // sender, so a control event that cannot enter it must be committed
        // to the bounded outbox instead of being dropped.
        for index in 0..CONTROL_CAPACITY as u64 {
            let filler = RunEvent::new(session_id(), run.clone(), index, started_payload());
            bed.shared
                .control_tx
                .try_reserve()
                .expect("a filler fits the declared control bound")
                .send(filler);
        }
        assert_eq!(bed.shared.control_tx.capacity(), 0);
        let buffered = RunEvent::new(session_id(), run.clone(), 0, usage_payload());
        bed.shared
            .outbox
            .lock()
            .expect("the control outbox is readable")
            .push_back(buffered.clone());
        bed.shared.outbox_events.store(1, Ordering::SeqCst);
        bed.shared
            .outbox_bytes
            .store(control_event_bytes(&buffered), Ordering::SeqCst);

        // The only consumer disappears while an event is committed to the
        // outbox. The flusher retires undeliverable ownership and classifies
        // the channel as closed rather than as saturation.
        drop(bed.control);
        tokio::time::timeout(FLUSH_WAIT, flush_control(bed.shared.clone()))
            .await
            .expect("the flusher settles on a closed control channel");

        assert!(
            bed.shared.control_closed.load(Ordering::SeqCst),
            "a vanished consumer is classified as closed, never as saturation"
        );
        let outbox = bed
            .shared
            .outbox
            .lock()
            .expect("the control outbox is readable");
        assert!(
            outbox.is_empty(),
            "permanently undeliverable events are retired"
        );
        assert!(!bed.shared.flushing.load(Ordering::SeqCst));
        drop(outbox);
        assert_eq!(bed.shared.outbox_events.load(Ordering::SeqCst), 0);
        assert_eq!(bed.shared.outbox_bytes.load(Ordering::SeqCst), 0);
        ensure_flusher(&bed.shared);
        assert!(
            !bed.shared.flushing.load(Ordering::SeqCst),
            "closed transport is terminal and cannot schedule another pass"
        );
    });
}
#[test]
fn closed_control_transport_discards_undeliverable_events_without_rescheduling() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("outbox-respawn");
    let rt = test_rt();
    rt.block_on(async {
        // Two committed events and no consumer. The flusher must retain
        // both in order. A disconnected receiver is terminal, so it must
        // not respawn itself while those events remain undeliverable.
        let first = RunEvent::new(session_id(), run.clone(), 0, usage_payload());
        let second = RunEvent::new(session_id(), run.clone(), 1, started_payload());
        {
            let mut outbox = bed
                .shared
                .outbox
                .lock()
                .expect("the control outbox is readable");
            outbox.push_back(first.clone());
            outbox.push_back(second.clone());
        }
        bed.shared.outbox_events.store(2, Ordering::SeqCst);
        bed.shared.outbox_bytes.store(
            control_event_bytes(&first) + control_event_bytes(&second),
            Ordering::SeqCst,
        );
        drop(bed.control);
        ensure_flusher(&bed.shared);

        tokio::time::timeout(FLUSH_WAIT, async {
            while !bed.shared.control_closed.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the flusher classifies the vanished consumer and stops");

        assert!(bed.shared.control_closed.load(Ordering::SeqCst));
        assert!(!bed.shared.flushing.load(Ordering::SeqCst));
        let outbox = bed
            .shared
            .outbox
            .lock()
            .expect("the control outbox is readable");
        assert!(
            outbox.is_empty(),
            "undeliverable events are retired on permanent closure"
        );
        drop(outbox);
        assert_eq!(bed.shared.outbox_events.load(Ordering::SeqCst), 0);
        assert_eq!(bed.shared.outbox_bytes.load(Ordering::SeqCst), 0);
        ensure_flusher(&bed.shared);
        assert!(
            !bed.shared.flushing.load(Ordering::SeqCst),
            "a retained outbox does not restart a flusher after closure"
        );
    });
}
#[test]
fn stored_source_survives_summary_truncation_and_hard_context_projection() {
    for mode in 0..3 {
        let directory = std::env::temp_dir().join(format!(
            "nxa-runtime-store-compaction-{}-{}",
            std::process::id(),
            next_incarnation()
        ));
        let run = run_id("store-compaction");
        let mut active = active_for(&run);
        active.conversation = vec![
            ModelContextItem::user_text("old task").unwrap(),
            ModelContextItem::assistant_text("old-answer", "old source history ".repeat(400))
                .unwrap(),
            ModelContextItem::user_text("current task").unwrap(),
        ];
        active.history_len = 2;
        active.inherited_history = true;
        active.source_cursor = active.conversation.len();
        let original = active.conversation.clone();
        let session = active.session.clone();
        let mut store = open_test_session_store(&directory);
        store
            .initialize_session(
                &SessionCheckpoint::new(
                    session.clone(),
                    STORE_FORMAT_REVISION,
                    0,
                    Vec::new(),
                    "profile",
                )
                .unwrap(),
            )
            .unwrap();
        store
            .append_source_items(&session, &run, &original)
            .unwrap();
        let provider = Arc::new(ScriptedProvider::new(if mode == 0 {
            vec![stop_turn("Earlier task facts."), stop_turn("new answer")]
        } else {
            vec![stop_turn("new answer")]
        }));
        let (runtime, _streams) = Runtime::try_new_with_session_store(
            RuntimeConfig {
                limits: Limits::m0_test(),
                policy: Policy::m0_test(),
                has_approval_handler: true,
            },
            provider,
            Vec::new(),
            ModelInstructions::default(),
            store,
        )
        .unwrap();
        if mode < 2 {
            active.context_management.window = Some(
                nxa_core::ContextWindow::new(
                    if mode == 0 { 16_384 } else { 4096 },
                    nxa_core::ContextWindowSource::Configured,
                )
                .unwrap(),
            );
            active.context_management.policy = nxa_core::ContextManagementPolicy::new(
                if mode == 0 { 20 } else { 65 },
                10,
                if mode == 0 {
                    nxa_core::ContextCompactionStrategy::Summarize
                } else {
                    nxa_core::ContextCompactionStrategy::Truncate
                },
            )
            .unwrap();
        } else {
            assert!(compact_context(&mut active, 2).is_ok());
        }
        test_rt().block_on(async {
            runtime.shared.state.lock().await.active = Some(active);
            if mode == 0 {
                assert!(matches!(
                    runtime.on_calling_model(&run).await,
                    Ok(RunState::CallingModel)
                ));
            }
            assert!(matches!(
                runtime.on_calling_model(&run).await,
                Err(Terminal {
                    outcome: RunOutcome::Completed,
                    ..
                })
            ));
            assert!(
                runtime
                    .shared
                    .state
                    .lock()
                    .await
                    .active
                    .as_ref()
                    .unwrap()
                    .persistence_error
                    .is_none()
            );
        });
        drop(runtime);
        let reopened = open_test_session_store(&directory);
        let records = reopened.load_source_records(&session, 0, 10).unwrap();
        assert_eq!(records.len(), 4, "mode {mode}");
        assert_eq!(
            records[..3]
                .iter()
                .map(|record| record.item().clone())
                .collect::<Vec<_>>(),
            original
        );
        assert_eq!(
            records[3].item(),
            &ModelContextItem::assistant_text("item-0", "new answer").unwrap()
        );
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
#[test]
fn session_store_intent_failure_prevents_tool_dispatch() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-session-store-failure-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    #[cfg(unix)]
    let store = open_test_session_store(&directory);
    #[cfg(not(unix))]
    let store = Box::new(FailingStore::new(
        open_test_session_store(&directory),
        true,
        false,
    )) as Box<dyn SessionStore + Send>;
    let provider = Arc::new(ScriptedProvider::new(Vec::new()));
    let read = Arc::new(ScriptedTool::new("host_read", None));
    let (runtime, _streams) = Runtime::try_new_with_session_store(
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

    #[cfg(unix)]
    {
        std::fs::remove_dir_all(&directory).unwrap();
        std::fs::write(&directory, "block store directory creation").unwrap();
    }
    let run = run_id("persistent-intent-failure");
    let call = read_call(&run, call_id("persistent-intent-failure"));
    let mut active = active_for(&run);
    active.current = Some(current_call(&call, None));
    test_rt().block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        assert!(matches!(
            runtime.on_executing(&run).await,
            Ok(RunState::RecordingResult)
        ));
        assert_eq!(read.execution_count(), 0);
        assert!(
            runtime
                .shared
                .state
                .lock()
                .await
                .active
                .as_ref()
                .unwrap()
                .persistence_error
                .is_some()
        );
    });
    drop(runtime);
    #[cfg(unix)]
    std::fs::remove_file(directory).unwrap();
    #[cfg(not(unix))]
    std::fs::remove_dir_all(directory).unwrap();
}
