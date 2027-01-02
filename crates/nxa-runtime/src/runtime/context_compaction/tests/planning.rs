use super::*;

#[test]
fn eligible_history_uses_one_structured_summary_request() {
    let (mut shared, _data) = shared_with_data();
    let directory = attach_archive(&mut shared, "single-structured-summary");
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).unwrap();
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "historical fact ".repeat(2_200)).unwrap();
    active.source_cursor = active.conversation.len();
    let original = active.conversation.clone();

    let request = prepare(&shared, &mut active);

    assert_eq!(active.conversation, original);
    assert_eq!(active.turns_used, 1);
    let stage = active.pending_compaction.as_ref().expect("summary staged");
    assert_eq!(stage.summary_chunks.len(), 1, "fits one summary request");
    assert_eq!(request.instructions().agent(), SUMMARY_PROMPT);
    for heading in [
        "Objective",
        "Constraints",
        "Decisions",
        "Progress",
        "Files/Symbols",
        "Tests/Evidence",
        "Open questions",
        "Next steps",
    ] {
        assert!(request.instructions().agent().contains(heading));
    }
    assert!(
        request
            .conversation()
            .iter()
            .any(|item| matches!(item, ModelContextItem::UserText(text)
                if text.as_str().contains("Historical material")))
    );
    let run = active.run.clone();
    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop("Objective: keep one summary request.\nNext steps: verify."),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 1, "single summary call commits");
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Objective: keep one summary request.\nNext steps: verify.")
    );
    drop(shared);
    let _ = std::fs::remove_dir_all(directory);
}
#[test]
fn pre_compaction_pruning_skips_summary_when_pressure_clears() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(131_072, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(80, 10, ContextCompactionStrategy::Summarize).unwrap();
    for n in 0..5 {
        active
            .conversation
            .extend(large_write_exchange(&active.run, n, 60_000));
    }
    let original = active.conversation.clone();
    let output_reserve = active.context_management.output_reserve_tokens(131_072);
    let before = normal_request(&shared, &active, &turn(), &original)
        .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error));
    assert!(estimate(&active, &before) >= 104_857);

    let request = prepare(&shared, &mut active);

    assert_eq!(active.conversation, original, "source records stay exact");
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 0, "no LLM summary call was spent");
    assert_eq!(request.instructions().agent(), shared.instructions.agent());
    assert!(request.conversation().iter().any(
        |item| matches!(item, ModelContextItem::AssistantCall { call, .. }
                if call.args().as_str().contains(nxa_context::PRUNED_ARGUMENTS_KEY))
    ));
    assert!(!request.conversation().iter().any(
        |item| matches!(item, ModelContextItem::AssistantCall { call, .. }
                if call.args().as_str().contains(&"x".repeat(1_000)))
    ));
    let input = estimate(&active, &request);
    assert!(input + output_reserve <= 131_072);
    assert!(input < active.context_management.compaction_trigger_tokens(131_072));
}
#[test]
fn pre_compaction_pruning_clears_hard_byte_guard_without_summary() {
    let (mut shared, _data) = shared_with_data();
    let directory = attach_archive(&mut shared, "prune-hard-byte-guard");
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(1_000_000, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(80, 10, ContextCompactionStrategy::Summarize).unwrap();
    for n in 0..70 {
        active
            .conversation
            .extend(large_write_exchange(&active.run, n, 60_000));
    }
    active.source_cursor = active.conversation.len();
    assert!(over_byte_budget(&active));
    let original = active.conversation.clone();

    let request = prepare(&shared, &mut active);

    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 0);
    assert_eq!(request.instructions().agent(), shared.instructions.agent());
    assert!(request.conversation().iter().any(
        |item| matches!(item, ModelContextItem::AssistantCall { call, .. }
                if call.args().as_str().contains(nxa_context::PRUNED_ARGUMENTS_KEY))
    ));
    drop(shared);
    let _ = std::fs::remove_dir_all(directory);
}
#[test]
fn oversized_archived_window_plans_summary_instead_of_hard_limit() {
    let (mut shared, _data) = shared_with_data();
    Arc::get_mut(&mut shared)
        .expect("fixture has unique shared owner")
        .limits
        .max_model_turns_per_run = 100;
    let directory = attach_archive(&mut shared, "oversized-window-summary");
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(262_144, ContextWindowSource::Configured).expect("window"));
    active.context_management.policy =
        ContextManagementPolicy::new(65, 10, ContextCompactionStrategy::Summarize).expect("policy");
    for n in 0..8 {
        active
            .conversation
            .extend(reasoning_heavy_unknown_exchange(&active.run, n, 140_000));
    }
    active.source_cursor = active.conversation.len();
    assert!(over_byte_budget(&active));
    assert!(byte_projection_deferred(&shared, &active));
    let original = active.conversation.clone();

    let request = prepare(&shared, &mut active);
    assert!(request.enabled_tools().is_empty());
    assert_eq!(request.instructions().agent(), SUMMARY_PROMPT);
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_some());
    assert_eq!(active.turns_used, 1);
    drop(shared);
    let _ = std::fs::remove_dir_all(directory);
}
#[tokio::test]
async fn hard_byte_projection_failure_defers_to_archived_summary() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-deferred-byte-projection-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    ));
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 100;
    limits.event_control_capacity = 4_096;
    limits.event_data_capacity = 4_096;
    let provider = Arc::new(Scripted {
        requests: StdMutex::new(Vec::new()),
        script: StdMutex::new((0..128).map(|_| stop("partial summary")).collect()),
    });
    let store = open_test_session_store(&directory);
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
        ModelInstructions::default(),
        store,
    )
    .expect("runtime with archive");
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(262_144, ContextWindowSource::Configured).expect("window"));
    active.context_management.policy =
        ContextManagementPolicy::new(65, 10, ContextCompactionStrategy::Summarize).expect("policy");
    for n in 0..8 {
        active
            .conversation
            .extend(reasoning_heavy_unknown_exchange(&active.run, n, 140_000));
    }
    active.source_cursor = active.conversation.len();
    assert!(over_byte_budget(&active));
    assert!(compact_live_context(&runtime.shared, &mut active).is_err());
    assert!(byte_projection_deferred(&runtime.shared, &active));
    let original = active.conversation.clone();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);

    assert_eq!(
        runtime
            .on_calling_model(&run)
            .await
            .unwrap_or_else(|terminal| panic!(
                "deferred byte projection failed: {:?}",
                terminal.error
            )),
        RunState::CallingModel
    );
    while runtime
        .shared
        .state
        .lock()
        .await
        .active
        .as_ref()
        .is_some_and(|active| active.pending_compaction.is_some())
    {
        assert_eq!(
            runtime
                .on_calling_model(&run)
                .await
                .unwrap_or_else(|terminal| panic!(
                    "summary continuation failed: {:?}",
                    terminal.error
                )),
            RunState::CallingModel
        );
    }
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().expect("active run");
    assert_ne!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
    assert!(retained_context_bytes(active) < conversation_bytes(&original));
    assert_eq!(
        active
            .conversation
            .iter()
            .filter(|item| nxa_context::is_retained_evidence(item))
            .count(),
        5,
        "removed unknown-effect groups keep compact evidence"
    );
    assert_eq!(active.derived_memory.as_deref(), Some("partial summary"));
    assert!(context_calls_are_paired(&active.conversation));
    let requests = provider.requests.lock().expect("requests");
    assert!(requests.len() > 1);
    assert!(requests.iter().all(|request| {
        request.instructions().agent() == SUMMARY_PROMPT && request.enabled_tools().is_empty()
    }));
    drop(state);
    drop(runtime);
    let _ = std::fs::remove_dir_all(directory);
}
#[test]
fn oversized_history_is_summarized_in_bounded_rolling_chunks_before_commit() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(32_768, ContextWindowSource::Configured).unwrap());
    active.conversation[1] =
        ModelContextItem::assistant_text("large-old-answer", "historical fact λ ".repeat(8_000))
            .unwrap();
    let original = active.conversation.clone();
    let first = prepare(&shared, &mut active);
    let chunk_count = active
        .pending_compaction
        .as_ref()
        .expect("staged summary")
        .summary_chunks
        .len();
    assert!(chunk_count > 1);
    assert!(estimate(&active, &first) + u64::from(first.max_output_tokens().unwrap()) <= 32_768);
    assert_eq!(active.conversation, original);

    for index in 0..chunk_count {
        let run = active.run.clone();
        assert_eq!(
            ingest_summary(
                &shared,
                &mut active,
                &run,
                stop(&format!("Rolling historical facts through chunk {index}.")),
                &mut StreamedPrefix::default(),
            )
            .unwrap_or_else(|terminal| panic!("chunk failed: {:?}", terminal.error)),
            RunState::CallingModel
        );
        if index + 1 < chunk_count {
            assert_eq!(
                active.conversation, original,
                "commit only after final chunk"
            );
            assert!(active.derived_memory.is_none());
            let request = prepare_context_request(
                &shared,
                &mut active,
                &TurnId::new(format!("summary-chunk-{index}")).unwrap(),
            )
            .unwrap_or_else(|terminal| panic!("next chunk failed: {:?}", terminal.error));
            assert!(request.conversation().iter().any(|item| matches!(item,
                ModelContextItem::AssistantText { text, .. }
                    if text.as_str().contains(&format!("through chunk {index}."))
            )));
            assert!(
                estimate(&active, &request) + u64::from(request.max_output_tokens().unwrap())
                    <= 32_768
            );
        }
    }
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.history_len, 0);
    assert!(active.conversation.len() < original.len());
    assert!(
        active
            .derived_memory
            .as_deref()
            .unwrap()
            .contains("through chunk")
    );
}
#[test]
fn protected_context_floor_skips_summary_when_no_summary_can_fit() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[2] =
        ModelContextItem::user_text("critical task ".repeat(1200)).expect("bounded current task");
    let original = active.conversation.clone();

    let terminal = prepare_context_request(&shared, &mut active, &turn())
        .expect_err("protected context cannot fit even without derived summary memory");

    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(
        terminal.error.as_ref().map(AgentError::message),
        Some(
            "protected context cannot fit the configured input and output budget; summary call skipped"
        )
    );
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 0, "do not spend a summary request");
}
#[test]
fn repeated_empty_summary_stops_at_retry_limit_without_discarding_history() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    let original = active.conversation.clone();
    active.derived_memory = Some("Prior accepted memory.".to_owned());
    let run = active.run.clone();
    let terminal = loop {
        prepare(&shared, &mut active);
        match ingest_summary(
            &shared,
            &mut active,
            &run,
            stop(" "),
            &mut StreamedPrefix::default(),
        ) {
            Ok(RunState::CallingModel) => {
                assert_eq!(active.conversation, original);
                assert_eq!(
                    active.derived_memory.as_deref(),
                    Some("Prior accepted memory.")
                );
            }
            Err(terminal) => break terminal,
            Ok(state) => panic!("unexpected state: {state:?}"),
        }
    };
    assert_eq!(terminal.outcome, RunOutcome::Failed);
    assert_eq!(terminal.error.unwrap().category(), ErrorCategory::Protocol);
    assert_eq!(active.turns_used, 2, "one initial attempt and one retry");
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.conversation, original);
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Prior accepted memory.")
    );
}
#[test]
fn output_limited_summary_splits_and_retries_without_accepting_partial_text() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    active.derived_memory = Some("Prior accepted memory.".to_owned());
    let first = prepare(&shared, &mut active);
    assert_eq!(first.reasoning_effort(), Some(ReasoningEffort::Low));
    let original_chunk_bytes = active.pending_compaction.as_ref().unwrap().summary_chunks[0].len();
    let run = active.run.clone();

    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            output_limited_summary("unaccepted partial reasoning and summary"),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("summary retry failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    assert_eq!(active.conversation, original);
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Prior accepted memory.")
    );
    let stage = active.pending_compaction.as_ref().unwrap();
    assert_eq!(stage.summary_retry_depth, 1);
    assert_eq!(stage.summary_chunks.len(), 2);

    let retry = prepare(&shared, &mut active);
    assert_eq!(retry.reasoning_effort(), Some(ReasoningEffort::Low));
    let retry_source = match &retry.conversation()[0] {
        ModelContextItem::UserText(text) => text.as_str(),
        _ => panic!("summary history is supplied as user text"),
    };
    assert!(retry_source.starts_with("Historical material"));
    assert!(!retry_source.contains("unaccepted partial"));
    assert!(retry_source.len() < original_chunk_bytes);

    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop("Established: importer.py:get_class_members reads members.\nRuled out: inspect.isclassmethod is unavailable.\nOpen: classmethod-wrapped property behavior.\nNext: add regression test."),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("summary chunk failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    assert_eq!(active.conversation, original, "no early history commit");
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Prior accepted memory.")
    );
    let second = prepare(&shared, &mut active);
    assert!(second.conversation().iter().any(|item| matches!(item,
        ModelContextItem::AssistantText { text, .. }
            if text.as_str().contains("inspect.isclassmethod is unavailable")
    )));
    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop("Established: Python descriptor behavior reproduced.\nRuled out: inspect.isclassmethod is unavailable.\nOpen: exact Sphinx fix.\nNext: add focused test before editing."),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("final summary chunk failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    assert!(active.pending_compaction.is_none());
    assert!(active.conversation.len() < original.len());
    let memory = active.derived_memory.as_deref().unwrap();
    assert!(memory.contains("inspect.isclassmethod is unavailable"));
    assert!(memory.contains("exact Sphinx fix"));
    assert!(!memory.contains("unaccepted partial"));
}
#[test]
fn summary_output_limit_stops_after_two_splits_without_retrying_same_chunk() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    prepare(&shared, &mut active);
    let run = active.run.clone();

    for expected_depth in 1..=MAX_SUMMARY_OUTPUT_RETRIES {
        assert!(matches!(
            ingest_summary(
                &shared,
                &mut active,
                &run,
                output_limited_summary("partial"),
                &mut StreamedPrefix::default()
            ),
            Ok(RunState::CallingModel)
        ));
        let stage = active
            .pending_compaction
            .as_ref()
            .expect("staging remains pending");
        assert_eq!(stage.summary_retry_depth, expected_depth);
        assert_eq!(active.conversation, original);
        prepare(&shared, &mut active);
    }

    let terminal = ingest_summary(
        &shared,
        &mut active,
        &run,
        output_limited_summary("partial"),
        &mut StreamedPrefix::default(),
    )
    .expect_err("third consecutive output limit must stop rather than repeat the chunk");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(
        terminal.error.unwrap().category(),
        ErrorCategory::ResourceLimit
    );
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.conversation, original);
    assert!(active.derived_memory.is_none());
}
#[test]
fn accepted_summary_chunk_resets_the_output_limit_split_allowance() {
    let (mut shared, _data) = shared_with_data();
    Arc::get_mut(&mut shared)
        .expect("fixture has unique shared owner")
        .limits
        .max_model_turns_per_run = 100;
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(32_768, ContextWindowSource::Configured).unwrap());
    active.conversation[1] =
        ModelContextItem::assistant_text("large-old-answer", "historical fact ".repeat(8_000))
            .unwrap();
    let original = active.conversation.clone();
    prepare(&shared, &mut active);
    assert!(
        active
            .pending_compaction
            .as_ref()
            .unwrap()
            .summary_chunks
            .len()
            > 1,
        "this fixture needs a second chunk to accept"
    );
    let run = active.run.clone();

    for expected_depth in 1..=MAX_SUMMARY_OUTPUT_RETRIES {
        assert!(matches!(
            ingest_summary(
                &shared,
                &mut active,
                &run,
                output_limited_summary("unaccepted partial"),
                &mut StreamedPrefix::default(),
            ),
            Ok(RunState::CallingModel)
        ));
        assert_eq!(
            active
                .pending_compaction
                .as_ref()
                .unwrap()
                .summary_retry_depth,
            expected_depth
        );
        assert_eq!(active.conversation, original);
        prepare(&shared, &mut active);
    }

    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop("First accepted chunk summary."),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("chunk acceptance failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    {
        let stage = active.pending_compaction.as_ref().unwrap();
        assert_eq!(stage.summary_index, 1, "the next chunk is now current");
        assert_eq!(
            stage.summary_retry_depth, 0,
            "accepting a chunk refreshes the split allowance"
        );
        assert_eq!(
            stage.summary_memory.as_deref(),
            Some("First accepted chunk summary.")
        );
    }
    assert_eq!(active.conversation, original);

    prepare(&shared, &mut active);
    assert!(matches!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            output_limited_summary("unaccepted partial"),
            &mut StreamedPrefix::default(),
        ),
        Ok(RunState::CallingModel)
    ));
    assert_eq!(
        active
            .pending_compaction
            .as_ref()
            .unwrap()
            .summary_retry_depth,
        1,
        "the next chunk may split again after an accepted chunk"
    );
    assert_eq!(active.conversation, original);
    assert!(active.derived_memory.is_none());
}
#[test]
fn summary_output_limit_stops_when_the_current_chunk_cannot_split() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    prepare(&shared, &mut active);
    {
        let stage = active
            .pending_compaction
            .as_mut()
            .expect("summary stage is installed");
        stage.summary_chunks = vec!["x".to_owned()];
        stage.summary_index = 0;
        stage.summary_retry_depth = 0;
    }
    let run = active.run.clone();

    let terminal = ingest_summary(
        &shared,
        &mut active,
        &run,
        output_limited_summary("unaccepted partial"),
        &mut StreamedPrefix::default(),
    )
    .expect_err("an unsplittable chunk must stop instead of repeating unchanged");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(
        terminal.error.unwrap().category(),
        ErrorCategory::ResourceLimit
    );
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.conversation, original);
    assert!(active.derived_memory.is_none());
}
#[test]
fn oversized_safe_exchange_is_compacted_after_an_uncertain_exec() {
    for strategy in [
        ContextCompactionStrategy::Truncate,
        ContextCompactionStrategy::Summarize,
    ] {
        let (shared, _data) = shared_with_data();
        let mut active = context_run();
        known(&mut active, strategy);
        active
            .conversation
            .extend(context_exchange(&active.run, 0, 32));
        if let ModelContextItem::ToolResult { outcome, .. } = &mut active.conversation[2] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::Unknown,
                Evidence::HostObserved,
                "command completed; effects unknown",
                false,
            )
            .unwrap();
        }
        active
            .conversation
            .extend(context_exchange(&active.run, 1, 16_000));
        // Keep pressure after eager output previews so this still exercises
        // exchange reduction, not the cheaper request-only preview path.
        if let ModelContextItem::AssistantCall { reasoning, .. } = &mut active.conversation[3] {
            *reasoning = Some("r".repeat(6000));
        }
        active
            .conversation
            .extend(context_exchange(&active.run, 2, 32));
        let pinned = active.conversation[..3].to_vec();
        let latest = active.conversation[5..].to_vec();
        let result = prepare_context_request(&shared, &mut active, &turn());
        if strategy == ContextCompactionStrategy::Summarize {
            let request = result.unwrap_or_else(|terminal| {
                panic!(
                    "large old safe exchange was not summarized: {:?}",
                    terminal.error
                )
            });
            assert!(request.enabled_tools().is_empty());
            assert!(request.conversation().iter().any(|item| matches!(item,
                ModelContextItem::UserText(text) if text.as_str().contains("Historical material")
            )));
            let run = active.run.clone();
            ingest_summary(
                &shared,
                &mut active,
                &run,
                stop("Earlier safe inspection completed."),
                &mut StreamedPrefix::default(),
            )
            .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error));
            assert_eq!(active.conversation[..3], pinned);
            assert_eq!(active.conversation[5..], latest);
            assert!(context_calls_are_paired(&active.conversation));
            continue;
        }
        let request = match result {
            Ok(request) => request,
            Err(_) => panic!("truncate strategy should produce a request"),
        };
        assert!(request.max_output_tokens().is_some());
        if active.pending_compaction.is_some() {
            let run = active.run.clone();
            ingest_summary(
                &shared,
                &mut active,
                &run,
                stop("Earlier read-only inspection completed."),
                &mut StreamedPrefix::default(),
            )
            .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error));
        }
        assert_eq!(&active.conversation[..3], pinned);
        assert_eq!(&active.conversation[3..], latest);
        assert!(context_calls_are_paired(&active.conversation));
        assert!(prepare(&shared, &mut active).max_output_tokens().is_some());
    }
}
#[test]
fn repeated_summary_receives_previous_memory_and_replaces_it_with_bounded_memory() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    active.derived_memory = Some("Earlier summary from the same session.".to_owned());
    let request = prepare(&shared, &mut active);
    assert!(request.conversation().iter().any(|item| matches!(item, ModelContextItem::AssistantText { text, .. } if text.as_str().contains("Earlier summary from the same session."))));
    let run = active.run.clone();
    assert!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop("Merged bounded summary."),
            &mut StreamedPrefix::default()
        )
        .is_ok()
    );
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Merged bounded summary.")
    );
    assert!(
        matches!(active.conversation.first(), Some(ModelContextItem::UserText(text)) if text.as_str() == "current task")
    );
}
#[test]
fn hard_context_limits_include_projected_memory_and_automatic_note() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    known(&mut active, ContextCompactionStrategy::Truncate);
    active.derived_memory = Some("Bounded derived memory.".to_owned());
    for n in 0..3 {
        active
            .conversation
            .extend(context_exchange(&active.run, n, 20));
    }
    let reduction = compact_context(&mut active, 4)
        .unwrap_or_else(|terminal| panic!("compaction: {:?}", terminal.error))
        .expect("reduced");
    let request = prepare(&shared, &mut active);
    assert_eq!(request.conversation().len(), 4);
    assert_eq!(reduction.retained_items, 4);
    assert_eq!(
        reduction.retained_bytes,
        conversation_bytes(request.conversation())
            + request.instructions().payload_bytes()
            + request.context_note_bytes()
    );
    assert!(active.derived_memory.is_some());
}
#[tokio::test]
async fn buffered_summary_drain_limit_accounts_available_final_usage_without_committing() {
    let provider = Arc::new(Scripted {
        requests: StdMutex::new(Vec::new()),
        script: StdMutex::new(VecDeque::new()),
    });
    let mut limits = Limits::m0_test();
    limits.max_tool_output_bytes = 4;
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider,
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    let original = active.conversation.clone();
    prepare(&runtime.shared, &mut active);
    assert!(active.pending_compaction.is_some());
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    let events = vec![
        ProviderEvent::TextDelta {
            item_key: "summary".to_owned(),
            text: "abc".to_owned(),
        },
        ProviderEvent::TextDelta {
            item_key: "summary".to_owned(),
            text: "def".to_owned(),
        },
        ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            Usage::new(Some(1234), Some(2), UsageFinality::Final),
            None,
        )),
    ];
    let (sender, mut receiver) = mpsc::channel(PROVISIONAL_STREAM_CAPACITY);
    let bytes = Arc::new(Semaphore::new(PROVISIONAL_STREAM_BYTE_CAPACITY));
    for event in &events[..2] {
        let permit = bytes
            .clone()
            .try_acquire_many_owned(provisional_event_bytes(event) as u32)
            .expect("buffered byte capacity");
        sender
            .try_send((event.clone(), permit))
            .expect("buffered prefix");
    }
    let mut prefix = StreamedPrefix::default();
    runtime
        .drain_stream(&run, &turn(), &mut receiver, &mut prefix)
        .await;
    assert_eq!(bytes.available_permits(), PROVISIONAL_STREAM_BYTE_CAPACITY);
    assert!(
        prefix.exceeded.is_some(),
        "the queued second fragment exceeds the output bound during drain"
    );
    let terminal = runtime
        .check_completed_stream_limits(&run, &events, &mut prefix, false)
        .await
        .expect_err("stream limit");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(
        terminal.error.expect("limit cause").category(),
        ErrorCategory::ResourceLimit
    );
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().expect("active");
    assert_eq!(active.conversation, original);
    assert!(active.derived_memory.is_none());
    assert!(active.pending_compaction.is_some());
    assert_eq!(
        active
            .last_usage
            .expect("final usage retained")
            .input_tokens(),
        Some(1234)
    );
    assert_eq!(
        active
            .last_usage
            .expect("final usage retained")
            .output_tokens(),
        Some(2)
    );
    assert!(
        matches!(streams.control.try_recv().expect("usage event").payload(), EventPayload::UsageUpdated(usage) if usage.input_tokens() == Some(1234))
    );
    assert!(
        streams.data.try_recv().is_err(),
        "internal summary text never becomes an answer"
    );
}
#[test]
fn full_summary_probe_falls_back_to_bounded_chunks_at_byte_limit() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(131_072, ContextWindowSource::Configured).unwrap());
    active.conversation = vec![ModelContextItem::user_text("start").unwrap()];
    for n in 0..16 {
        active
            .conversation
            .push(ModelContextItem::assistant_text(format!("id{n}"), "a".repeat(65_360)).unwrap());
    }
    active.history_len = active.conversation.len();
    active
        .conversation
        .push(ModelContextItem::user_text("current task").unwrap());
    let budget = preferred_summary_chunk_budget(&shared, &active, &turn())
        .unwrap_or_else(|terminal| panic!("budget failed: {:?}", terminal.error));
    let removed = &active.conversation[..active.history_len];
    let chunks = summary_source_chunks(removed, budget);
    assert!(chunks.len() > 1, "fixture must require multiple chunks");
    for chunk in &chunks {
        assert!(
            matches!(
                summary_request(&shared, &active, &turn(), chunk, None),
                Ok(Some(_))
            ),
            "bounded chunk must be representable"
        );
    }
    match prepare_context_request_inner(&shared, &mut active, &turn()) {
        Ok(PreparedContextRequest::SummaryMapPending) => {}
        Ok(_) => panic!("chunked summary should enter the map phase"),
        Err(terminal) => panic!("probe failure aborted chunking: {:?}", terminal.error),
    }
    let stage = active.pending_compaction.as_ref().expect("summary staged");
    assert_eq!(stage.summary_chunks.len(), chunks.len());
}
#[test]
fn summary_commit_uses_the_pruned_candidate_request_view() {
    let (mut shared, _data) = shared_with_data();
    let directory = attach_archive(&mut shared, "commit-pruned-view");
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(131_072, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).unwrap();
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "a".repeat(60_000)).unwrap();
    let mut results = Vec::new();
    for n in 0..18 {
        let mut pair = large_write_exchange(&active.run, n, 60_000);
        results.push(pair.pop().unwrap());
        active.conversation.extend(pair);
    }
    active.conversation.extend(results);
    active.source_cursor = active.conversation.len();
    assert!(compact_live_context(&shared, &mut active).is_err());
    assert!(byte_projection_deferred(&shared, &active));
    let _request = prepare(&shared, &mut active);
    assert!(active.pending_compaction.is_some());
    let run = active.run.clone();
    if let Err(terminal) = ingest_summary(
        &shared,
        &mut active,
        &run,
        stop("pruned-compatible summary"),
        &mut StreamedPrefix::default(),
    ) {
        panic!(
            "commit rejected the validated pruned view: {:?}",
            terminal.error
        );
    }
    assert!(active.pending_compaction.is_none());
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("pruned-compatible summary")
    );
    drop(shared);
    let _ = std::fs::remove_dir_all(directory);
}
