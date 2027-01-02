use super::*;

#[test]
fn access_recovery_that_cannot_fit_preserves_failure_without_notice_or_dispatch() {
    for retry_after in [None, Some("3600")] {
        let mut correlation = nxa_core::CorrelationData::new();
        if let Some(seconds) = retry_after {
            correlation.push("retry_after_seconds", seconds).unwrap();
        }
        let error = AgentError::with_correlation(
            ErrorCategory::RateLimited,
            "provider rate limit reached",
            correlation,
            RetryGuidance::RetryAfterBackoff,
        )
        .unwrap();
        let mut bed = make_bed(
            Limits::m0_test(),
            true,
            vec![vec![ProviderEvent::Failed(error.clone())]],
            None,
            None,
        );
        let run = run_id("retry-cannot-fit");
        test_rt().block_on(async {
            let mut active = active_for(&run);
            if retry_after.is_none() {
                active.access_failure_attempts = 1;
                active.deadline = StdInstant::now() + Duration::from_secs(1);
            }
            install(&bed, active).await;
            let terminal = bed.runtime.on_calling_model(&run).await.unwrap_err();
            assert_eq!(terminal.outcome, RunOutcome::Failed);
            assert_eq!(terminal.error, Some(error));
            while let Ok(event) = bed.control.try_recv() {
                assert!(!matches!(
                    event.payload(),
                    EventPayload::ModelRequestRetrying { .. }
                ));
            }
        });
        assert_eq!(bed.provider.call_count(), 1);
    }
}
#[test]
fn oversized_edit_discards_the_whole_turn_and_replans_only_once() {
    let mut limits = Limits::m0_test();
    limits.max_arg_assembly_bytes = Limits::DEFAULT_ARG_ASSEMBLY_BYTES;
    let bed = make_bed(limits, true, Vec::new(), None, None);
    let run = run_id("large-edit");
    test_rt().block_on(async {
        let active = active_for(&run);
        let conversation = active.conversation.clone();
        install(&bed, active).await;
        let args = format!(
            r#"{{"path":"page","content":"{}"}}"#,
            "x".repeat(limits.max_arg_assembly_bytes)
        );
        for attempt in 0..2 {
            let events = vec![
                ProviderEvent::ToolCallReady(
                    CallCandidate::new("a", "ref-a", "host_read", "{}").unwrap(),
                ),
                ProviderEvent::ToolCallDelta {
                    item_key: "b".into(),
                    assembled_bytes: args.len(),
                },
                ProviderEvent::ToolCallReady(
                    CallCandidate::new("b", "ref-b", "host_write", &args).unwrap(),
                ),
                ProviderEvent::TurnFinished(TurnFinished::new(
                    FinishReason::ToolCalls,
                    Usage::new(None, None, UsageFinality::Final),
                    None,
                )),
            ];
            let result = bed
                .runtime
                .ingest_model_batch(
                    &run,
                    &turn_id(&format!("edit-{attempt}")),
                    events,
                    &mut StreamedPrefix::default(),
                )
                .await;
            if attempt == 0 {
                assert!(matches!(result, Ok(RunState::CallingModel)));
            } else {
                assert_limit(result, "tool arguments exceed the configured byte limit; split the edit into smaller patches");
            }
            let state = bed.shared.state.lock().await;
            let active = state.active.as_ref().unwrap();
            assert_eq!(active.call_seq, 0);
            assert!(active.queue.is_empty());
            assert_eq!(active.conversation, conversation);
            assert!(active.response_recovery_note.unwrap().contains("host_patch"));
        }
    });
}
#[test]
fn oversized_edit_recovery_requires_a_valid_stateless_edit_turn() {
    for case in ["read", "malformed", "duplicate", "continuation"] {
        let mut limits = Limits::m0_test();
        limits.max_arg_assembly_bytes = 8;
        let bed = make_bed(limits, true, Vec::new(), None, None);
        let run = run_id(case);
        test_rt().block_on(async {
            install(&bed, active_for(&run)).await;
            let (name, args) = if case == "read" {
                ("host_read", r#"{"path":"page"}"#)
            } else if case == "malformed" {
                ("host_write", r#"{"path":"page""#)
            } else {
                (
                    "host_patch",
                    r#"{"path":"page","old_text":"a","new_text":"b"}"#,
                )
            };
            let call = CallCandidate::new("a", "ref-a", name, args).unwrap();
            let mut events = vec![ProviderEvent::ToolCallReady(call.clone())];
            if case == "duplicate" {
                events.push(ProviderEvent::ToolCallReady(call));
            }
            let continuation = (case == "continuation").then(|| {
                ContinuationData::new(nxa_core::DEFAULT_ADAPTER_IDENTITY, "cov-profile", vec![1])
                    .unwrap()
            });
            events.push(ProviderEvent::TurnFinished(TurnFinished::new(
                FinishReason::ToolCalls,
                Usage::new(None, None, UsageFinality::Final),
                continuation,
            )));
            let result = bed
                .runtime
                .ingest_model_batch(&run, &turn_id(case), events, &mut StreamedPrefix::default())
                .await;
            let Err(terminal) = result else {
                panic!("{case} must not replan");
            };
            let category = match case {
                "duplicate" => ErrorCategory::Protocol,
                "malformed" => ErrorCategory::InvalidInput,
                _ => ErrorCategory::ResourceLimit,
            };
            assert_eq!(terminal.error.unwrap().category(), category);
            assert_eq!(inspect(&bed, |a| a.pending_output_retry).await, Some(None));
            assert_eq!(inspect(&bed, |a| a.call_seq).await, Some(0));
        });
    }
}
#[test]
fn executing_records_an_honest_outcome_before_any_dispatch() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("pre-dispatch");
    let rt = test_rt();
    rt.block_on(async {
        // Cancelled before dispatch: unknown effect, no dispatch.
        let call = read_call(&run, call_id("cancelled"));
        let mut active = active_for(&run);
        active.cancelled = true;
        active.current = Some(current_call(&call, None));
        install(&bed, active).await;
        let step = bed.runtime.on_executing(&run).await;
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(
            inspect(&bed, recorded).await,
            Some((
                ExecutionStatus::Cancelled,
                EffectState::Unknown,
                "cancelled before dispatch".to_owned(),
            )),
            "a cancelled dispatch claims no effect and states the reason"
        );
        assert_eq!(
            inspect(&bed, |active| active.force_terminal).await,
            Some(Some(RunOutcome::Cancelled))
        );
        assert_eq!(bed.read.execution_count(), 0);

        // Deadline passed before dispatch: timed out, no dispatch.
        let call = read_call(&run, call_id("deadline"));
        let mut active = active_for(&run);
        active.deadline = StdInstant::now() - Duration::from_secs(1);
        active.current = Some(current_call(&call, None));
        install(&bed, active).await;
        let step = bed.runtime.on_executing(&run).await;
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(
            inspect(&bed, recorded).await,
            Some((
                ExecutionStatus::TimedOut,
                EffectState::Unknown,
                "run deadline passed before dispatch".to_owned(),
            ))
        );
        assert_eq!(
            inspect(&bed, |active| active.force_terminal).await,
            Some(Some(RunOutcome::LimitReached))
        );
        assert_eq!(bed.read.execution_count(), 0);

        // An approval binding that expired between the decision and the
        // dispatch is denied without claiming a timeout or an effect.
        let call = read_call(&run, call_id("expired-grant"));
        let approval = approval_id("expired");
        let expired = binding_for(&run, &call, approval, Duration::ZERO);
        let mut active = active_for(&run);
        active.current = Some(current_call(&call, Some(expired)));
        install(&bed, active).await;
        let step = bed.runtime.on_executing(&run).await;
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(
            inspect(&bed, recorded).await,
            Some((
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                "approval binding mismatch".to_owned(),
            )),
            "an unusable grant is denied as not started, never retried"
        );
        assert_eq!(
            inspect(&bed, |active| active.force_terminal).await,
            Some(None),
            "a denied dispatch lets the run continue honestly"
        );
        assert_eq!(bed.read.execution_count(), 0);
    });
}
#[test]
fn finish_run_records_an_outcome_a_step_never_recorded() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("unrecorded-outcome");
    let rt = test_rt();
    rt.block_on(async {
        let call = write_call(&run, call_id("decided-outcome"));
        let mut active = active_for(&run);
        // The call already produced an outcome that no recording step
        // consumed, and no current call is left to re-report.
        active.outcome_slot = Some((call.call().clone(), cancelled_outcome("left over")));
        install(&bed, active).await;

        bed.runtime
            .finish_run(&run, RunOutcome::Cancelled, None)
            .await;

        let finished = bed
            .control
            .try_recv()
            .expect("the pending outcome is published at finalization");
        let EventPayload::ToolFinished(info) = finished.payload() else {
            panic!("a pending call outcome is published as ToolFinished");
        };
        assert_eq!(info.call, *call.call());
        assert_eq!(info.outcome.status(), ExecutionStatus::Cancelled);
        assert_eq!(info.outcome.effect(), EffectState::Unknown);

        let terminal = bed
            .control
            .try_recv()
            .expect("the terminal follows the retained outcome");
        assert!(terminal.is_terminal());
        assert!(bed.control.try_recv().is_err());
        let state = bed.shared.state.lock().await;
        let last = state.last.as_ref().expect("the finished run is retained");
        assert_eq!(last.outcome, RunOutcome::Cancelled);
        assert_eq!(last.outcomes.len(), 1);
        assert_eq!(last.outcomes[0].call, *call.call());
    });
}
#[test]
fn awaiting_without_a_current_call_returns_to_validation() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("awaiting-no-current");
    let rt = test_rt();
    rt.block_on(async {
        // The approval wait observes no current call: the step hands the
        // run back to validation instead of waiting on a missing binding.
        let mut active = active_for(&run);
        active.phase = RunState::AwaitingApproval;
        install(&bed, active).await;

        let step = bed.runtime.on_awaiting(&run).await;
        assert!(matches!(step, Ok(RunState::ValidatingTools)));
        assert!(bed.control.try_recv().is_err());
    });
}
#[test]
fn awaiting_a_bindingless_call_continues_to_execution() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("awaiting-no-binding");
    let rt = test_rt();
    rt.block_on(async {
        // A current call with no approval binding needs no decision: the
        // wait hands straight over to execution.
        let call = read_call(&run, call_id("bindingless"));
        let mut active = active_for(&run);
        active.phase = RunState::AwaitingApproval;
        active.current = Some(current_call(&call, None));
        install(&bed, active).await;

        let step = bed.runtime.on_awaiting(&run).await;
        assert!(matches!(step, Ok(RunState::ExecutingTool)));
        assert_eq!(bed.read.execution_count(), 0);
        assert!(bed.control.try_recv().is_err());
    });
}
#[test]
fn executing_a_call_with_no_recorded_tool_is_refused_before_dispatch() {
    let mut bed = make_bed(Limits::m0_test(), false, Vec::new(), None, None);
    let run = run_id("executing-no-current");
    let rt = test_rt();
    rt.block_on(async {
        // An execution step with nothing to execute hands back to
        // validation rather than inventing a call.
        install(&bed, active_for(&run)).await;

        let step = bed.runtime.on_executing(&run).await;
        assert!(matches!(step, Ok(RunState::ValidatingTools)));
        assert_eq!(bed.read.execution_count(), 0);
        assert!(bed.control.try_recv().is_err());
    });
}
#[test]
fn executing_an_unregistered_or_changed_tool_is_denied_without_dispatch() {
    let bed = make_bed(Limits::m0_test(), false, Vec::new(), None, None);
    let run = run_id("executing-tool-changed");
    let rt = test_rt();
    rt.block_on(async {
        // A tool identity the registry no longer carries.
        let unknown = ToolCall::new(
            run.clone(),
            turn_id("topup"),
            call_id("unknown"),
            tool_id("host_absent"),
            NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid arguments"),
        );
        let mut active = active_for(&run);
        active.current = Some(current_call(&unknown, None));
        install(&bed, active).await;

        let step = bed.runtime.on_executing(&run).await;
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(
            inspect(&bed, recorded).await,
            Some((
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                "unknown tool".to_owned(),
            )),
            "a vanished tool is denied as not started"
        );

        // A tool identity that shares the name but not the revision.
        let changed = ToolCall::new(
            run.clone(),
            turn_id("topup"),
            call_id("changed"),
            ToolId::new("host_read", M0_REVISION + 1).expect("valid tool identity"),
            NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid arguments"),
        );
        let mut active = active_for(&run);
        active.current = Some(current_call(&changed, None));
        install(&bed, active).await;

        let step = bed.runtime.on_executing(&run).await;
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(
            inspect(&bed, recorded).await,
            Some((
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                "tool revision changed".to_owned(),
            )),
            "a changed tool revision is denied as not started"
        );
        assert_eq!(bed.read.execution_count(), 0);
    });
}
#[test]
fn a_recording_step_with_nothing_recorded_returns_to_validation() {
    let mut bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("nothing-recorded");
    let rt = test_rt();
    rt.block_on(async {
        let call = read_call(&run, call_id("recorded"));
        let mut active = active_for(&run);
        active.current = Some(current_call(&call, None));
        install(&bed, active).await;

        let step = bed.runtime.on_recording(&run).await;
        assert!(
            matches!(step, Ok(RunState::ValidatingTools)),
            "a step with nothing to record returns to validation"
        );
        assert_eq!(
            inspect(&bed, |active| active.outcomes.len()).await,
            Some(0),
            "no outcome is fabricated for an unrecorded call"
        );
        assert_eq!(
            inspect(&bed, |active| active.conversation.len()).await,
            Some(0)
        );
        assert!(bed.control.try_recv().is_err());
        assert_eq!(
            inspect(&bed, |active| {
                active.outcome_slot.is_none() && active.force_terminal.is_none()
            })
            .await,
            Some(true)
        );
    });
}
#[test]
fn session_store_records_intent_before_dispatch_and_actual_outcome_afterward() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-session-store-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let mut store = open_test_session_store(&directory);
    let provider = Arc::new(ScriptedProvider::new(Vec::new()));
    let read = Arc::new(ScriptedTool::new("host_read", None));
    let run = run_id("persistent-tool");
    let mut active = active_for(&run);
    let checkpoint = SessionCheckpoint::new(
        active.session.clone(),
        STORE_FORMAT_REVISION,
        0,
        Vec::new(),
        active.profile.clone(),
    )
    .unwrap();
    store.initialize_session(&checkpoint).unwrap();
    store
        .append_source_items(
            &active.session,
            &run,
            &[ModelContextItem::user_text("read something").unwrap()],
        )
        .unwrap();
    // This fixture starts after model admission; its context is outside
    // this operation-record-focused test.
    active.source_cursor = 1;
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
    let call = read_call(&run, call_id("persistent-tool"));
    active.current = Some(current_call(&call, None));
    test_rt().block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        assert!(matches!(
            runtime.on_executing(&run).await,
            Ok(RunState::RecordingResult)
        ));
        assert_eq!(read.execution_count(), 1);
        assert!(matches!(
            runtime.on_recording(&run).await,
            Ok(RunState::Preparing)
        ));
    });
    drop(runtime);

    let reopened = open_test_session_store(&directory);
    let journal = stored_operations(&directory);
    assert!(journal.contains("run-persistent-tool"));
    assert!(journal.contains("call-persistent-tool"));
    assert!(journal.contains("succeeded"));
    assert!(journal.contains("known_applied"));
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn unavailable_backend_is_rejected_before_dispatch() {
    let run = run_id("backend-unavailable-before-dispatch");
    let tool = Arc::new(UnavailableBackendTool::new("host_read"));
    let (runtime, _streams) = Runtime::try_new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        vec![ToolRegistration::read(tool.clone())],
    )
    .unwrap();
    let call = read_call(&run, call_id("unavailable-before"));
    let mut active = active_for(&run);
    active.current = Some(current_call(&call, None));
    test_rt().block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        assert!(matches!(
            runtime.on_executing(&run).await,
            Ok(RunState::RecordingResult)
        ));
        assert_eq!(tool.execution_count(), 0, "no call is dispatched");
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        let (_, outcome) = active.outcome_slot.as_ref().unwrap();
        assert_eq!(outcome.status(), ExecutionStatus::Failed);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert!(outcome.content().contains("not dispatched"));
        assert_eq!(active.force_terminal, Some(RunOutcome::Failed));
        assert_eq!(
            active.terminal_error.as_ref().map(AgentError::category),
            Some(ErrorCategory::ToolFailure)
        );
    });
}
#[test]
fn unavailable_backend_stops_the_run_after_recording_the_outcome() {
    let run = run_id("backend-unavailable");
    let tool = Arc::new(UnavailableBackendTool::new("host_read"));
    tool.ready.store(true, Ordering::SeqCst);
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-unavailable-store-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let mut store = open_test_session_store(&directory);
    let mut active = active_for(&run);
    store
        .initialize_session(
            &SessionCheckpoint::new(
                active.session.clone(),
                STORE_FORMAT_REVISION,
                0,
                Vec::new(),
                active.profile.clone(),
            )
            .unwrap(),
        )
        .unwrap();
    store
        .append_source_items(
            &active.session,
            &run,
            &[ModelContextItem::user_text("read something").unwrap()],
        )
        .unwrap();
    active.source_cursor = 1;
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        vec![ToolRegistration::read(tool.clone())],
        ModelInstructions::default(),
        store,
    )
    .unwrap();
    let call = read_call(&run, call_id("unavailable"));
    active.current = Some(current_call(&call, None));
    test_rt().block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        assert!(matches!(
            runtime.on_executing(&run).await,
            Ok(RunState::RecordingResult)
        ));
        assert_eq!(tool.execution_count(), 1);
        assert_eq!(tool.backend_state(), BackendState::Unavailable);
        assert!(matches!(
            runtime.on_recording(&run).await,
            Ok(RunState::Finished)
        ));
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.terminal, Some(RunOutcome::Failed));
        assert_eq!(
            active.terminal_error.as_ref().map(AgentError::category),
            Some(ErrorCategory::ToolFailure)
        );
        assert_eq!(active.outcomes.len(), 1);
        assert_eq!(active.outcomes[0].effect, EffectState::KnownApplied);
    });
    drop(runtime);
    let journal = stored_operations(&directory);
    assert!(journal.contains("call-unavailable"));
    assert!(journal.contains("known_applied"));
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn a_full_tool_set_skips_the_implicit_archive_tool_instead_of_failing() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-full-tool-set-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let store = open_test_session_store(&directory);
    let tools = (0..nxa_core::provider::MAX_TOOL_DEFINITIONS)
        .map(|index| {
            ToolRegistration::read(Arc::new(ScriptedTool::new(&format!("tool-{index}"), None)))
        })
        .collect();
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        tools,
        ModelInstructions::default(),
        store,
    )
    .unwrap();
    assert_eq!(
        runtime.shared.tool_definitions.len(),
        nxa_core::provider::MAX_TOOL_DEFINITIONS
    );
    assert!(
        !runtime
            .shared
            .tool_definitions
            .iter()
            .any(|spec| spec.id().name() == "host_archive")
    );
    drop(runtime);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn session_store_registers_the_read_only_archive_retrieval_tool() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-archive-registration-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let store = open_test_session_store(&directory);
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
        ModelInstructions::default(),
        store,
    )
    .unwrap();
    assert!(
        runtime
            .shared
            .tool_definitions
            .iter()
            .any(|spec| spec.id().name() == "host_archive")
    );
    assert!(runtime.shared.tool_definitions.iter().any(|spec| {
        spec.id().name() == "host_archive" && spec.input_schema_json().contains("\"output_ref\"")
    }));
    assert_eq!(
        runtime
            .shared
            .tools
            .get("host_archive")
            .map(|tool| tool.access),
        Some(ToolAccess::Read)
    );
    drop(runtime);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn explicit_list_and_restore_load_bounded_history_without_execution() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-restore-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let session = SessionId::new("sess-recover").unwrap();
    let old_run = run_id("interrupted");
    let call = read_call(&old_run, call_id("unfinished"));
    let source = vec![
        ModelContextItem::user_text("perform a read").unwrap(),
        ModelContextItem::assistant_call("item-call", "provider-ref", call.clone()).unwrap(),
    ];
    let mut store = open_test_session_store(&directory);
    store
        .initialize_session(
            &SessionCheckpoint::new(
                session.clone(),
                STORE_FORMAT_REVISION,
                0,
                Vec::new(),
                "old-profile",
            )
            .unwrap(),
        )
        .unwrap();
    store
        .append_source_items(&session, &old_run, &source)
        .unwrap();

    let provider = Arc::new(ScriptedProvider::new(vec![stop_turn("continued")]));
    let tool = Arc::new(ScriptedTool::new("host_read", None));
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        provider.clone(),
        vec![ToolRegistration::read(tool.clone())],
        ModelInstructions::default(),
        store,
    )
    .unwrap();
    test_rt().block_on(async {
        let listed = runtime
            .handle(Command::ListSessions(
                ListSessionsCommand::new(RequestId::new("req-list-recovered").unwrap(), 4).unwrap(),
            ))
            .await
            .0;
        assert_eq!(listed.reply(), CommandReply::Accepted);
        assert!(listed.has_sessions());
        assert_eq!(listed.sessions().len(), 1);
        assert_eq!(listed.sessions()[0].session, session);
        assert_eq!(provider.call_count(), 0);

        let restored = runtime
            .handle(Command::RestoreSession(RestoreSessionCommand {
                request: RequestId::new("req-restore-recovered").unwrap(),
                session: session.clone(),
            }))
            .await
            .0;
        assert_eq!(restored.reply(), CommandReply::Accepted);
        assert_eq!(restored.restored_session(), Some(&session));
        assert!(restored.restored_history().starts_with(&source));
        assert!(matches!(
            restored.restored_history().last(),
            Some(ModelContextItem::ToolResult { outcome, .. })
                if outcome.effect() == EffectState::Unknown
        ));
        assert_eq!(restored.restored_omitted_items(), 0);
        assert_eq!(provider.call_count(), 0, "restore must not call the model");
        assert_eq!(tool.execution_count(), 0, "restore must not execute tools");
        {
            let state = runtime.shared.state.lock().await;
            assert_eq!(state.history.len(), 1);
            let restored_items = &state.history.front().unwrap().items;
            assert_eq!(restored_items.len(), 3);
            assert!(matches!(
                restored_items[1],
                ModelContextItem::AssistantCall { .. }
            ));
            assert!(matches!(
                &restored_items[2],
                ModelContextItem::ToolResult { outcome, .. }
                    if outcome.status() == ExecutionStatus::Interrupted
                        && outcome.effect() == EffectState::Unknown
                        && outcome.evidence() == Evidence::Uncertain
            ));
        }

        let submitted = runtime
            .submit(
                SubmitCommand::new(
                    RequestId::new("req-continue-recovered").unwrap(),
                    session.clone(),
                    "continue safely",
                    "current-profile",
                )
                .unwrap(),
            )
            .await;
        assert_eq!(submitted.reply(), CommandReply::Accepted);
        while let Some(event) = streams.control.recv().await {
            if event.is_terminal() {
                break;
            }
        }
        assert_eq!(provider.call_count(), 1);
        assert_eq!(tool.execution_count(), 0, "old call is never replayed");
    });
    drop(runtime);
    let reopened = open_test_session_store(&directory);
    assert_eq!(reopened.last_source_sequence(&session).unwrap(), 4);
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[cfg(unix)]
#[test]
fn restored_branch_dispatches_only_retained_exchanges_and_new_input() {
    use nxa_session::rewind::{RewindRequest, Settlement};
    let directory = std::env::temp_dir().join(format!(
        "nxa-fork-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let mut store = nxa_session::DirectorySessionStore::open_append_only(&directory).unwrap();
    let source = SessionId::new("original").unwrap();
    let branch = SessionId::new("revised").unwrap();
    let cp = SessionCheckpoint::new(
        source.clone(),
        nxa_core::STORE_FORMAT_REVISION,
        7,
        vec![],
        "profile",
    )
    .unwrap();
    store.initialize_session(&cp).unwrap();
    let retained = [
        ModelContextItem::user_text("keep").unwrap(),
        ModelContextItem::assistant_text("answer", "kept").unwrap(),
    ];
    store
        .append_source_items(&source, &run_id("first"), &retained)
        .unwrap();
    store
        .append_source_items(
            &source,
            &run_id("last"),
            &[
                ModelContextItem::user_text("discard").unwrap(),
                ModelContextItem::assistant_text("answer", "obsolete").unwrap(),
            ],
        )
        .unwrap();
    let handle = SessionStoreHandle::new(Box::new(store));
    assert!(
        handle
            .fork_before(
                &source,
                &branch,
                &RewindRequest::new(3, 7, 3, Settlement::Idle)
            )
            .is_err()
    );
    let draft = handle
        .fork_before(
            &source,
            &branch,
            &RewindRequest::new(3, 7, 4, Settlement::Idle),
        )
        .unwrap();
    assert_eq!(draft.text, "discard");
    assert_eq!(handle.last_source_sequence(&source).unwrap(), 4);
    drop(handle);
    let provider = Arc::new(ScriptedProvider::new(vec![stop_turn("continued")]));
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        vec![],
        ModelInstructions::default(),
        Box::new(nxa_session::DirectorySessionStore::open_append_only(&directory).unwrap()),
    )
    .unwrap();
    test_rt().block_on(async {
        let restored = runtime
            .restore_before_model_selection(RestoreSessionCommand {
                request: RequestId::new("restore-fork").unwrap(),
                session: branch.clone(),
            })
            .await;
        assert_eq!(restored.restored_history(), &retained);
        assert_eq!(provider.call_count(), 0);
        let reply = runtime
            .submit(
                SubmitCommand::new(
                    RequestId::new("edited").unwrap(),
                    branch,
                    "new input",
                    "profile",
                )
                .unwrap(),
            )
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        while let Some(event) = streams.control.recv().await {
            if event.is_terminal() {
                break;
            }
        }
    });
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].continuation().is_none());
    let mut expected = retained.to_vec();
    expected.push(ModelContextItem::user_text("new input").unwrap());
    assert_eq!(requests[0].conversation(), expected);
    drop(runtime);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn runtime_persists_tool_call_and_result_before_continuing() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-session-tool-history-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let store = open_test_session_store(&directory);
    let read = Arc::new(ScriptedTool::new("host_read", None));
    let provider = Arc::new(ScriptedProvider::new(vec![
        {
            let mut events = vec![ProviderEvent::ToolCallReady(
                CallCandidate::new(
                    "item-call",
                    "provider-ref",
                    "host_read",
                    r#"{"path":"src"}"#,
                )
                .unwrap(),
            )];
            events.push(ProviderEvent::TurnFinished(TurnFinished::new(
                FinishReason::ToolCalls,
                Usage::new(None, None, UsageFinality::Final),
                None,
            )));
            events
        },
        stop_turn("finished after read"),
    ]));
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
    let command = SubmitCommand::new(
        RequestId::new("req-durable-tool-history").unwrap(),
        SessionId::new("sess-1").unwrap(),
        "read something",
        "test-profile",
    )
    .unwrap();

    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(command).await.reply(),
            CommandReply::Accepted
        );
        let finished = loop {
            let event = streams.control.recv().await.unwrap();
            if let EventPayload::RunFinished(finished) = event.payload() {
                break finished.clone();
            }
        };
        assert_eq!(finished.outcome(), RunOutcome::Completed);
    });
    assert_eq!(read.execution_count(), 1);
    drop(runtime);

    let reopened = open_test_session_store(&directory);
    let session = SessionId::new("sess-1").unwrap();
    let records = reopened.load_source_records(&session, 0, 10).unwrap();
    assert_eq!(records.len(), 4);
    assert!(matches!(
        records[1].item(),
        ModelContextItem::AssistantCall { .. }
    ));
    assert!(matches!(
        records[2].item(),
        ModelContextItem::ToolResult { .. }
    ));
    assert_eq!(
        records[3].item(),
        &ModelContextItem::assistant_text("item-0", "finished after read").unwrap()
    );
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn session_store_outcome_failure_preserves_observation_and_marks_save_failed() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-session-outcome-failure-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let mut store = open_test_session_store(&directory);
    let provider = Arc::new(ScriptedProvider::new(Vec::new()));
    let read = Arc::new(ScriptedTool::new("host_read", None));
    let run = run_id("persistent-outcome-failure");
    let mut active = active_for(&run);
    let checkpoint = SessionCheckpoint::new(
        active.session.clone(),
        STORE_FORMAT_REVISION,
        0,
        Vec::new(),
        active.profile.clone(),
    )
    .unwrap();
    store.initialize_session(&checkpoint).unwrap();
    store
        .append_source_items(
            &active.session,
            &run,
            &[ModelContextItem::user_text("read something").unwrap()],
        )
        .unwrap();
    active.source_cursor = 1;
    #[cfg(not(unix))]
    let store: Box<dyn SessionStore + Send> = Box::new(FailingStore::new(store, false, true));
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

    let call = read_call(&run, call_id("persistent-outcome-failure"));
    active.current = Some(current_call(&call, None));
    test_rt().block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        assert!(matches!(
            runtime.on_executing(&run).await,
            Ok(RunState::RecordingResult)
        ));
        assert_eq!(read.execution_count(), 1);

        #[cfg(unix)]
        {
            std::fs::remove_dir_all(&directory).unwrap();
            std::fs::write(&directory, "block store directory creation").unwrap();
        }
        assert!(matches!(
            runtime.on_recording(&run).await,
            Ok(RunState::Finished)
        ));
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.terminal, Some(RunOutcome::Failed));
        assert!(active.persistence_error.is_some());
        assert_eq!(active.outcomes.len(), 1);
        assert_eq!(active.outcomes[0].effect, EffectState::KnownApplied);
        let terminal_error = active.terminal_error.clone();
        drop(state);
        runtime
            .finish_run(&run, RunOutcome::Failed, terminal_error)
            .await;
        let finished = loop {
            let event = streams
                .control
                .recv()
                .await
                .expect("terminal control event is delivered");
            if let EventPayload::RunFinished(finished) = event.payload() {
                break finished.clone();
            }
        };
        assert_eq!(finished.persistence(), PersistenceState::SaveFailed);
        assert!(finished.persistence_error().is_some());
    });
    drop(runtime);
    #[cfg(unix)]
    std::fs::remove_file(directory).unwrap();
    #[cfg(not(unix))]
    std::fs::remove_dir_all(directory).unwrap();
}
