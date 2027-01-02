use super::*;

#[test]
fn diagnostic_routing_protects_terminal_and_tolerates_failed_writer() {
    let mut bytes = Vec::new();
    diagnostic_to(format_args!("metadata"), &mut bytes, true);
    assert!(bytes.is_empty());
    diagnostic_to(format_args!("metadata"), &mut bytes, false);
    assert_eq!(bytes, b"metadata\n");
    diagnostic_to(format_args!("metadata"), &mut std::io::sink(), true);

    struct Broken;
    impl std::io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("private failure detail"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    diagnostic_to(format_args!("metadata"), &mut Broken, false);
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let _runtime = bed.runtime.clone().with_diagnostic_writer(Broken);
    assert!(bed.shared.diagnostic_writer.lock().unwrap().is_none());
}
#[test]
fn diagnostic_writers_are_runtime_local() {
    let a = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let b = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let capture_a = DiagnosticCapture::default();
    let capture_b = DiagnosticCapture::default();
    let _a = a.runtime.clone().with_diagnostic_writer(capture_a.clone());
    let _b = b.runtime.clone().with_diagnostic_writer(capture_b.clone());
    a.shared.diagnostic(format_args!("runtime-a"));
    b.shared.diagnostic(format_args!("runtime-b"));
    let a = String::from_utf8(capture_a.0.lock().unwrap().clone()).unwrap();
    let b = String::from_utf8(capture_b.0.lock().unwrap().clone()).unwrap();
    assert!(a.contains("runtime-a") && !a.contains("runtime-b"));
    assert!(b.contains("runtime-b") && !b.contains("runtime-a"));
}
#[test]
fn archive_retrieval_reads_original_source_records_for_the_active_session() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-archive-e2e-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let store = open_test_session_store(&directory);
    let mut body = "a".repeat(4096);
    body.push_str("middle-marker");
    body.push_str(&"b".repeat(4096));
    let body_len = body.len();
    let mut tool = ScriptedTool::new("host_exec", None);
    tool.outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownNotApplied,
        Evidence::HostObserved,
        body,
        false,
    )
    .unwrap();
    let tool = Arc::new(tool);
    let provider = Arc::new(ArchiveFollowupProvider {
        calls: AtomicUsize::new(0),
    });
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::development(&directory).unwrap(),
            has_approval_handler: true,
        },
        provider.clone(),
        vec![ToolRegistration::process(tool)],
        ModelInstructions::default(),
        store,
    )
    .unwrap();
    test_rt().block_on(async {
        let submitted = runtime
            .submit(
                SubmitCommand::new(
                    RequestId::new("req-archive-e2e").expect("valid request"),
                    SessionId::new("sess-1").expect("valid session"),
                    "do work",
                    "test-profile",
                )
                .expect("submit builds"),
            )
            .await;
        assert_eq!(submitted.reply(), CommandReply::Accepted);
        loop {
            let event = streams.control.recv().await.unwrap();
            if let EventPayload::RunFinished(finished) = event.payload() {
                assert_eq!(finished.outcome(), RunOutcome::Completed);
                break;
            }
        }
        assert_eq!(provider.calls.load(Ordering::SeqCst), 4);
    });
    drop(runtime);
    let reopened = open_test_session_store(&directory);
    let session = SessionId::new("sess-1").unwrap();
    let records = reopened.load_source_records(&session, 0, 32).unwrap();
    assert!(records.iter().any(|record| matches!(
        record.item(),
        ModelContextItem::ToolResult { outcome, .. }
            if outcome.content().contains("middle-marker")
                && outcome.content().len() == body_len
    )));
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn runtime_persists_user_and_completed_assistant_source_items() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-session-history-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let store = open_test_session_store(&directory);
    let provider = Arc::new(ScriptedProvider::new(vec![stop_turn("durable answer")]));
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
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

    let command = SubmitCommand::new(
        RequestId::new("req-durable-history").unwrap(),
        SessionId::new("sess-1").unwrap(),
        "do work",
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
        assert_eq!(finished.persistence(), PersistenceState::Saved);
    });
    drop(runtime);

    let reopened = open_test_session_store(&directory);
    let session = SessionId::new("sess-1").unwrap();
    let records = reopened.load_source_records(&session, 0, 10).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[0].item(),
        &ModelContextItem::user_text("do work").unwrap()
    );
    assert_eq!(
        records[1].item(),
        &ModelContextItem::assistant_text("item-0", "durable answer").unwrap()
    );
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[cfg(unix)]
#[test]
fn append_only_restore_omits_old_sources_and_continues_at_the_durable_tail() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-append-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let session = SessionId::new("long-history").unwrap();
    let mut store = nxa_session::DirectorySessionStore::open_append_only(&directory).unwrap();
    store
        .initialize_session(
            &SessionCheckpoint::new(session.clone(), STORE_FORMAT_REVISION, 0, vec![], "profile")
                .unwrap(),
        )
        .unwrap();
    let old_run = run_id("old-run");
    let batch = vec![ModelContextItem::user_text("earlier").unwrap(); 256];
    for _ in 0..65 {
        store
            .append_source_items(&session, &old_run, &batch)
            .unwrap();
    }
    let last = store
        .append_source_items(
            &session,
            &old_run,
            &[
                ModelContextItem::user_text("last exchange").unwrap(),
                ModelContextItem::assistant_call(
                    "last-call",
                    "ref",
                    read_call(&old_run, call_id("unfinished")),
                )
                .unwrap(),
            ],
        )
        .unwrap();
    store.close_session(&session);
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
        Box::new(store),
    )
    .unwrap();
    test_rt().block_on(async {
        let restored=runtime.restore_before_model_selection(RestoreSessionCommand {
            request: RequestId::new("restore-tail").unwrap(),
            session: session.clone(),
        }).await;
        assert_eq!(restored.reply(),CommandReply::Accepted);
        assert!(restored.restored_omitted_items()>0);
        assert_eq!(restored.restored_omitted_items()+restored.restored_history().len(),last as usize+1);
        assert!(matches!(restored.restored_history().last(),
            Some(ModelContextItem::ToolResult{outcome,..}) if outcome.effect()==EffectState::Unknown));
        assert_eq!(provider.call_count(),0);
        let reply=runtime.submit(SubmitCommand::new(
            RequestId::new("continue-tail").unwrap(),session.clone(),"continue","profile"
        ).unwrap()).await;
        assert_eq!(reply.reply(),CommandReply::Accepted);
        while let Some(event)=streams.control.recv().await {
            if event.is_terminal(){break}
        }
        assert_eq!(tool.execution_count(),0);
        assert_eq!(provider.call_count(),1);
    });
    drop(runtime);
    let store = nxa_session::DirectorySessionStore::open_append_only(&directory).unwrap();
    assert_eq!(store.last_source_sequence(&session).unwrap(), last + 2);
    drop(store);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn runtimes_share_one_serialized_session_store_handle() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-shared-store-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let store = open_test_session_store(&directory);
    let handle = SessionStoreHandle::new(store);
    let (first, mut streams) = Runtime::try_new_with_session_store_handle(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(ScriptedProvider::new(vec![stop_turn("saved")])),
        Vec::new(),
        ModelInstructions::default(),
        handle.clone(),
    )
    .unwrap();
    let (second, _streams) = Runtime::try_new_with_session_store_handle(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
        ModelInstructions::default(),
        handle.clone(),
    )
    .unwrap();
    test_rt().block_on(async {
        let response = first
            .submit(
                SubmitCommand::new(
                    RequestId::new("req-shared-store").unwrap(),
                    SessionId::new("sess-shared").unwrap(),
                    "persist me",
                    "profile",
                )
                .unwrap(),
            )
            .await;
        assert_eq!(response.reply(), CommandReply::Accepted);
        while let Some(event) = streams.control.recv().await {
            if event.is_terminal() {
                break;
            }
        }
        let listed = second
            .handle(Command::ListSessions(
                ListSessionsCommand::new(RequestId::new("req-shared-list").unwrap(), 10).unwrap(),
            ))
            .await
            .0;
        assert_eq!(listed.reply(), CommandReply::Accepted);
        assert_eq!(listed.sessions().len(), 1);
        assert_eq!(listed.sessions()[0].session.as_str(), "sess-shared");
    });
    drop(first);
    drop(second);
    drop(handle);
    let reopened = open_test_session_store(&directory);
    assert_eq!(
        reopened
            .last_source_sequence(&SessionId::new("sess-shared").unwrap())
            .unwrap(),
        2
    );
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn stored_unknown_exec_groups_are_summarized_without_changing_archived_sources() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-store-unknown-summary-{}-{}",
        std::process::id(),
        next_incarnation()
    ));
    let run = run_id("stored-unknown-summary");
    let mut active = active_for(&run);
    active.conversation = vec![ModelContextItem::user_text("continue safely").unwrap()];
    let mut groups = Vec::new();
    for n in 0..5 {
        let old = n < 2;
        let call = ToolCall::new(
            run.clone(),
            turn_id(&format!("stored-exec-{n}")),
            call_id(&format!("stored-exec-{n}")),
            tool_id("host_exec"),
            NormalizedArgs::new(format!(r#"{{"command":"perform-operation-{n}"}}"#)).unwrap(),
        );
        let item = format!("stored-exec-item-{n}");
        let reference = format!("stored-exec-reference-{n}");
        let group = vec![
            ModelContextItem::assistant_reasoning(
                // Preserve summary pressure after old output bodies become previews.
                format!("original reasoning {n}; ").repeat(if old { 800 } else { 1 }),
            )
            .unwrap(),
            ModelContextItem::assistant_call(&item, &reference, call.clone()).unwrap(),
            ModelContextItem::tool_result(
                call.call().clone(),
                item,
                reference,
                call.tool().clone(),
                ToolOutcome::new(
                    if old {
                        ExecutionStatus::TimedOut
                    } else {
                        ExecutionStatus::Succeeded
                    },
                    if old {
                        EffectState::Unknown
                    } else {
                        EffectState::KnownApplied
                    },
                    if old {
                        Evidence::Uncertain
                    } else {
                        Evidence::HostObserved
                    },
                    format!("original output {n}; ").repeat(if old { 800 } else { 4 }),
                    false,
                )
                .unwrap(),
            )
            .unwrap(),
        ];
        active.conversation.extend(group.clone());
        groups.push(group);
    }
    active.source_cursor = active.conversation.len();
    active.context_management.window = Some(
        nxa_core::ContextWindow::new(32768, nxa_core::ContextWindowSource::Configured).unwrap(),
    );
    active.context_management.policy = nxa_core::ContextManagementPolicy::new(
        50,
        10,
        nxa_core::ContextCompactionStrategy::Summarize,
    )
    .unwrap();
    let original = active.conversation.clone();
    let recent = groups[2..].concat();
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
    // Intentionally omit uncertainty from the model's summary: retained
    // execution evidence must be host-derived, not dependent on this text.
    let summary = "Earlier operations were attempted.";
    let provider = Arc::new(ScriptedProvider::new(vec![
        stop_turn(summary),
        stop_turn("new answer"),
    ]));
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        provider.clone(),
        Vec::new(),
        ModelInstructions::default(),
        store,
    )
    .unwrap();
    test_rt().block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        loop {
            assert!(matches!(
                runtime.on_calling_model(&run).await,
                Ok(RunState::CallingModel)
            ));
            let pending = runtime
                .shared
                .state
                .lock()
                .await
                .active
                .as_ref()
                .unwrap()
                .pending_compaction
                .is_some();
            if !pending {
                break;
            }
            assert!(
                provider.call_count() < 16,
                "summary is bounded by turn budget"
            );
        }
        assert!(
            provider.call_count() >= 1,
            "one summary request suffices for this eligible history"
        );
        {
            let mut state = runtime.shared.state.lock().await;
            let active = state.active.as_mut().unwrap();
            assert_eq!(active.derived_memory.as_deref(), Some(summary));
            assert_eq!(active.conversation[0], original[0]);
            assert_eq!(
                &active.conversation[active.conversation.len() - recent.len()..],
                recent.as_slice(),
                "the newest three completed groups, including reasoning, stay verbatim"
            );
            assert!(active.conversation.iter().all(|item| !matches!(
                item,
                ModelContextItem::AssistantCall { call, .. }
                    if call.call() == &call_id("stored-exec-0")
            )));
            let evidence = active
                .conversation
                .iter()
                .filter(|item| {
                    matches!(
                        item,
                        ModelContextItem::AssistantText { text, .. }
                            if text.as_str().contains("Unknown")
                                && text.as_str().contains("do not blindly retry")
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(
                evidence.len(),
                1,
                "older uncertain group keeps compact evidence; recent-tail group remains verbatim"
            );
            assert!(evidence.iter().any(|item| matches!(
                item,
                ModelContextItem::AssistantText { text, .. }
                    if text.as_str().contains("stored-exec-0")
                        && text.as_str().contains("host_exec")
                        && text.as_str().contains("perform-operation-0")
                        && text.as_str().contains("TimedOut")
                        && text.as_str().contains("Uncertain")
            )));
            assert!(active.conversation.iter().any(|item| matches!(
                item,
                ModelContextItem::AssistantCall { call, .. }
                    if call.call() == &call_id("stored-exec-1")
            )));
            let request =
                prepare_context_request(&runtime.shared, active, &turn_id("after-stored-summary"))
                    .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error));
            for item in &evidence {
                assert!(request.conversation().contains(item));
            }
            assert_eq!(
                &request.conversation()[request.conversation().len() - recent.len()..],
                recent.as_slice()
            );
            assert!(active.pending_compaction.is_none());
            assert!(active.persistence_error.is_none());
            assert_eq!(active.source_cursor, active.conversation.len());
        }
        assert!(matches!(
            runtime.on_calling_model(&run).await,
            Err(Terminal {
                outcome: RunOutcome::Completed,
                ..
            })
        ));
        assert!(provider.call_count() >= 2);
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
    let records = reopened.load_source_records(&session, 0, 100).unwrap();
    assert_eq!(records.len(), original.len() + 1);
    assert_eq!(
        records[..original.len()]
            .iter()
            .map(|record| record.item().clone())
            .collect::<Vec<_>>(),
        original,
        "reopening preserves exact calls, large reasoning and full uncertain outputs"
    );
    assert_eq!(
        records.last().unwrap().item(),
        &ModelContextItem::assistant_text("item-0", "new answer").unwrap()
    );
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn blocked_input_save_reserves_admission_without_holding_state_lock() {
    struct AdmissionStore(Gate);
    impl SessionStore for AdmissionStore {
        fn list_sessions(&self, _: usize) -> Result<Vec<nxa_core::SessionMetadata>, AgentError> {
            Ok(Vec::new())
        }
        fn load_session(&self, _: &SessionId) -> Result<SessionCheckpoint, AgentError> {
            Err(runtime_error(
                ErrorCategory::StorageFailure,
                "session not found",
            ))
        }
        fn save_checkpoint(&mut self, _: &SessionCheckpoint) -> Result<(), AgentError> {
            Ok(())
        }
        fn initialize_session(&mut self, _: &SessionCheckpoint) -> Result<bool, AgentError> {
            self.0.wait();
            Ok(true)
        }
        fn append_source_items(
            &mut self,
            _: &SessionId,
            _: &RunId,
            _: &[ModelContextItem],
        ) -> Result<u64, AgentError> {
            Ok(1)
        }
        fn record_intent(&mut self, _: &ToolIntentRecord) -> Result<(), AgentError> {
            Ok(())
        }
        fn record_outcome(&mut self, _: &ToolOutcomeRecord) -> Result<(), AgentError> {
            Ok(())
        }
    }
    let (gate, mut gate_handle) = gate();
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
        ModelInstructions::default(),
        Box::new(AdmissionStore(gate)),
    )
    .unwrap();
    test_rt().block_on(async {
        let submitter = runtime.clone();
        let command = SubmitCommand::new(
            RequestId::new("req-admission").unwrap(),
            session_id(),
            "input",
            "profile",
        )
        .unwrap();
        let duplicate = command.clone();
        let submitting = tokio::spawn(async move { submitter.submit(command).await });
        tokio::time::timeout(Duration::from_secs(1), gate_handle.entered.recv())
            .await
            .unwrap()
            .unwrap();
        let busy = tokio::time::timeout(Duration::from_secs(1), runtime.submit(duplicate))
            .await
            .unwrap();
        assert_eq!(busy.reply(), CommandReply::Busy);
        let run = busy.run().unwrap().clone();
        let cancelled = tokio::time::timeout(
            Duration::from_secs(1),
            runtime.cancel(CancelCommand {
                request: RequestId::new("req-cancel-admission").unwrap(),
                run,
            }),
        )
        .await
        .unwrap();
        assert_eq!(cancelled.reply(), CommandReply::Accepted);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), submitting)
                .await
                .unwrap()
                .unwrap()
                .reply(),
            CommandReply::Rejected
        );
        assert!(runtime.shared.state.lock().await.active.is_none());
        assert!(runtime.shared.store_uncertain.load(Ordering::SeqCst));
        gate_handle.release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while !runtime.shared.state.lock().await.quarantine.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    });
}
