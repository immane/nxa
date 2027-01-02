use super::*;

#[test]
fn budget_payload_categories_reconcile_without_double_counting_reasoning() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active.conversation = vec![
        ModelContextItem::user_text("private user 日本語").unwrap(),
        ModelContextItem::assistant_text_with_reasoning(
            "answer",
            "private answer",
            Some("private reasoning".into()),
        )
        .unwrap(),
        ModelContextItem::assistant_reasoning("private thinking".into()).unwrap(),
        ModelContextItem::assistant_text(
            nxa_context::EVIDENCE_KEY,
            format!("{}private evidence", nxa_context::EVIDENCE_LABEL),
        )
        .unwrap(),
    ];
    let mut exchange = context_exchange(&active.run, 0, 17);
    if let ModelContextItem::AssistantCall { reasoning, .. } = &mut exchange[0] {
        *reasoning = Some("call reasoning".into());
    }
    active.conversation.extend(exchange);
    active.conversation.push(
        ModelContextItem::assistant_denied_call(
            CallId::new("denied").unwrap(),
            CallCandidate::new("denied-item", "denied-ref", "unknown", "{bad").unwrap(),
            Some("denied reasoning".into()),
        )
        .unwrap(),
    );
    active.derived_memory = Some("private memory".into());
    let spec = ToolSpec::new(
        ToolId::new("host_read", nxa_core::M0_REVISION).unwrap(),
        "private description",
        "{}",
    )
    .unwrap();
    let request = normal_request(&shared, &active, &turn(), &active.conversation)
        .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error))
        .with_tool_definitions(vec![spec])
        .unwrap();
    let bytes = BudgetPayloadBytes::for_request(&request);
    assert_eq!(bytes.user_text, "private user 日本語".len());
    assert_eq!(bytes.assistant_text, "private answer".len());
    assert_eq!(
        bytes.reasoning,
        [
            "private reasoning",
            "private thinking",
            "call reasoning",
            "denied reasoning"
        ]
        .iter()
        .map(|s| s.len())
        .sum::<usize>()
    );
    assert_eq!(bytes.arguments, "{}".len() + "{bad".len());
    assert_eq!(bytes.tool_results, 17);
    assert_eq!(
        bytes.derived_memory,
        nxa_context::MEMORY_LABEL.len() + "private memory".len()
    );
    assert_eq!(
        bytes.retained_evidence,
        nxa_context::EVIDENCE_LABEL.len() + "private evidence".len()
    );
    assert_eq!(
        bytes.tool_definitions,
        "host_read".len() + "private description".len() + "{}".len()
    );
    assert!(bytes.identities > 0);
    let payload = request.instructions().payload_bytes()
        + request.context_note_bytes()
        + bytes.tool_definitions
        + request
            .conversation()
            .iter()
            .map(ModelContextItem::payload_bytes)
            .sum::<usize>();
    assert_eq!(bytes.total(), payload);
    let framing = (request.conversation().len() + 2) * 32 + request.tool_definitions().len() * 64;
    assert_eq!(
        estimated_input_tokens(&request),
        payload.div_ceil(3) as u64 + framing as u64
    );
}
#[test]
fn budget_diagnostics_distinguish_reserve_cap_purpose_and_unknown_window() {
    let (shared, _data) = shared_with_data();
    let capture = BudgetCapture::default();
    *shared.diagnostic_writer.lock().unwrap() = Some(Box::new(capture.clone()));
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(16_384, ContextWindowSource::Configured).unwrap());
    active.context_management.max_output_tokens = Some(2048);
    active.conversation = vec![ModelContextItem::user_text("PRIVATE_PAYLOAD").unwrap()];
    let request = prepare(&shared, &mut active);
    diagnose_budget(
        &shared,
        &active,
        &request,
        "dispatch",
        nxa_core::ModelRequestPurpose::Task,
    );
    let summary = summary_request(&shared, &active, &turn(), "PRIVATE_SOURCE", None)
        .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error))
        .unwrap();
    diagnose_budget(
        &shared,
        &active,
        &summary,
        "dispatch",
        nxa_core::ModelRequestPurpose::Summary,
    );
    active.context_management.window = None;
    let unknown = prepare(&shared, &mut active);
    diagnose_budget(
        &shared,
        &active,
        &unknown,
        "dispatch",
        nxa_core::ModelRequestPurpose::Task,
    );
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(!log.contains("PRIVATE"));
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("stage=dispatch purpose=Task window_tokens=Some(16384)"));
    assert!(lines[0].contains("configured_max_output_tokens=Some(2048) planning_output_reserve_tokens=Some(4096) request_max_output_tokens=Some(2048)"));
    assert!(lines[1].contains("purpose=Summary"));
    assert!(lines[1].contains("request_max_output_tokens=Some(4096)"));
    assert!(lines[2].contains("window_tokens=None"));
    assert!(lines[2].contains("planning_output_reserve_tokens=None"));
    assert!(
        lines
            .iter()
            .all(|line| line.contains("measurement=heuristic_not_provider_usage"))
    );
}
#[test]
fn budget_diagnostics_measure_previewed_results_without_rewriting_sources() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    known(&mut active, ContextCompactionStrategy::Summarize);
    for n in 0..4 {
        active
            .conversation
            .extend(context_exchange(&active.run, n, 4096));
    }
    let source = active.conversation.clone();
    let retained = normal_request(&shared, &active, &turn(), &source)
        .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error));
    let projected = preview_request_for_headroom(&active, retained.clone(), 4096, 1024)
        .unwrap_or_else(|terminal| panic!("preview failed: {:?}", terminal.error));
    let before = BudgetPayloadBytes::for_request(&retained);
    let after = BudgetPayloadBytes::for_request(&projected);
    assert!(after.tool_results < before.tool_results);
    assert_eq!(after.arguments, before.arguments);
    assert_eq!(after.identities, before.identities);
    assert_eq!(active.conversation, source);
    assert_eq!(
        after.tool_results,
        projected
            .conversation()
            .iter()
            .filter_map(|item| {
                if let ModelContextItem::ToolResult { outcome, .. } = item {
                    Some(outcome.content().len())
                } else {
                    None
                }
            })
            .sum::<usize>()
    );
}
#[test]
fn unknown_window_keeps_old_protection_without_automatic_calls_or_token_cap() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window = None;
    let original = active.conversation.clone();
    let request = prepare(&shared, &mut active);
    assert_eq!(request.conversation(), original);
    assert_eq!(request.max_output_tokens(), None);
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 0);
}
#[test]
fn threshold_stages_summary_without_mutating_history_and_valid_stop_commits() {
    let (shared, mut data) = shared_with_control();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    let original = active.conversation.clone();
    let request = prepare(&shared, &mut active);
    assert!(request.enabled_tools().is_empty());
    assert!(request.tool_definitions().is_empty());
    assert!(request.max_output_tokens().is_some());
    assert_eq!(request.reasoning_effort(), Some(ReasoningEffort::Low));
    assert!(active.pending_compaction.is_some());
    assert_eq!(active.conversation, original);
    assert_eq!(active.turns_used, 1);
    let run = active.run.clone();
    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop("Earlier task facts."),
            &mut StreamedPrefix::default()
        )
        .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    while active.pending_compaction.is_some() {
        assert_eq!(active.conversation, original, "history commits atomically");
        assert!(active.derived_memory.is_none(), "memory commits atomically");
        let _request = prepare(&shared, &mut active);
        assert_eq!(
            ingest_summary(
                &shared,
                &mut active,
                &run,
                stop("Earlier task facts."),
                &mut StreamedPrefix::default(),
            )
            .unwrap_or_else(|terminal| panic!("summary chunk failed: {:?}", terminal.error)),
            RunState::CallingModel
        );
    }
    assert_eq!(active.conversation.len(), 1);
    assert_eq!(active.history_len, 0);
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Earlier task facts.")
    );
    let request = prepare(&shared, &mut active);
    assert_eq!(
        request.conversation().last(),
        active.conversation.last(),
        "the new user request must follow derived memory"
    );
    assert!(request.conversation().iter().any(|item| matches!(item, ModelContextItem::AssistantText { text, .. } if text.as_str().contains(MEMORY_LABEL))));
    assert!(
        !request
            .instructions()
            .rendered_text()
            .contains("Earlier task facts.")
    );
    assert!(!request.context_note().contains("Earlier task facts."));
    assert!(!request.context_note().contains("occupancy"));
    assert!(request.context_note().contains("trigger 65%"));
    assert!(active.pending_compaction.is_none());
    let events: Vec<_> = std::iter::from_fn(|| data.try_recv().ok()).collect();
    assert!(active.last_usage.is_some());
    assert!(events.iter().any(|event| matches!(
        event.payload(),
        EventPayload::ContextReduced {
            method: nxa_core::ContextReductionMethod::Summarize,
            removed_items: 2,
            ..
        }
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.payload(), EventPayload::AssistantTextDelta(_)))
    );
}
#[test]
fn accepted_summary_above_soft_trigger_does_not_repeat_when_no_old_group_remains() {
    let (mut shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(8192, ContextWindowSource::Configured).expect("window"));
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).expect("policy");
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(500))
            .expect("answer");
    active.source_cursor = active.conversation.len();
    let incarnation = shared.incarnation;
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-context-compaction-{}-{}",
        std::process::id(),
        incarnation,
    ));
    Arc::get_mut(&mut shared)
        .expect("fixture has unique shared owner")
        .session_store = Some(Arc::new(StdMutex::new(open_test_session_store(&directory))));
    assert!(shared.session_store.is_some(), "archived requires a store");
    assert_eq!(active.source_cursor, active.conversation.len());
    assert!(active.persistence_error.is_none());
    assert!(!shared.store_uncertain.load(Ordering::SeqCst));

    prepare(&shared, &mut active);
    let run = active.run.clone();
    let summary = "useful retained summary ".repeat(300);
    while active.pending_compaction.is_some() {
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop(&summary),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error));
        if active.pending_compaction.is_some() {
            prepare(&shared, &mut active);
        }
    }

    let after = normal_request(&shared, &active, &turn(), &active.conversation)
        .unwrap_or_else(|_| panic!("post-summary request"));
    let after_input = estimate(&active, &after);
    assert!(
        after_input >= 8192 * 20 / 100,
        "fixture must remain above soft trigger"
    );
    assert!(after_input + reserve(8192) <= 8192);
    assert_eq!(active.turns_used, 1);
    assert!(active.pending_compaction.is_none());

    let _task_request = prepare(&shared, &mut active);
    assert_eq!(active.turns_used, 1, "no immediate second summary call");
    assert!(active.pending_compaction.is_none());
}
#[test]
fn compaction_target_follows_the_token_window_not_the_byte_guard() {
    let (_shared, _data) = shared_with_data();
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(1_000_000, ContextWindowSource::Configured).unwrap());
    assert_eq!(compaction_target(&active, 1_000_000, 10), 93_446);
    assert_eq!(summary_recent_retention(&active, 1_000_000, 16_384), 19_200);
    active.context_management.window =
        Some(ContextWindow::new(131_072, ContextWindowSource::Configured).unwrap());
    assert_eq!(compaction_target(&active, 131_072, 10), 9_830);
    let retention = summary_recent_retention(&active, 131_072, 16_384);
    assert!((12_000..=19_200).contains(&retention));
}
#[test]
fn direct_projected_estimator_matches_bounded_request_estimate() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    known(&mut active, ContextCompactionStrategy::Summarize);
    active.run_instructions = Some(
        ModelInstructions::new("agent guidance ".repeat(100), "environment".to_owned())
            .expect("instructions"),
    );
    active.instruction_bytes = active
        .run_instructions
        .as_ref()
        .expect("run instructions")
        .payload_bytes();
    active.derived_memory = Some("Earlier derived memory.".to_owned());
    active
        .conversation
        .extend(context_exchange(&active.run, 0, 512));
    let request = normal_request(&shared, &active, &turn(), &active.conversation)
        .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error));
    let request = preview_old_outputs(&active, request, true)
        .unwrap_or_else(|terminal| panic!("preview failed: {:?}", terminal.error));
    let direct = estimate_projected_items(
        &shared,
        &active,
        &active.conversation,
        active.derived_memory.as_deref(),
        true,
    )
    .unwrap_or_else(|terminal| panic!("direct estimate failed: {:?}", terminal.error));
    assert_eq!(direct, estimate(&active, &request));
}
#[test]
fn large_window_byte_pressure_alone_does_not_trigger_compaction() {
    let (mut shared, _data) = shared_with_data();
    Arc::get_mut(&mut shared)
        .expect("fixture has unique shared owner")
        .limits
        .max_model_turns_per_run = 100;
    let directory = attach_archive(&mut shared, "large-window-byte-pressure");
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(1_000_000, ContextWindowSource::Configured).expect("window"));
    active.context_management.policy =
        ContextManagementPolicy::new(80, 10, ContextCompactionStrategy::Summarize).expect("policy");
    for n in 0..6 {
        active
            .conversation
            .extend(reasoning_heavy_unknown_exchange(&active.run, n, 120_000));
    }
    active.source_cursor = active.conversation.len();
    let old_pressure_threshold =
        nxa_core::provider::MAX_CONVERSATION_BYTES.saturating_mul(65) / 100;
    assert!(retained_context_bytes(&active) >= old_pressure_threshold);
    assert!(retained_context_bytes(&active) <= nxa_core::provider::MAX_CONVERSATION_BYTES);
    let original = active.conversation.clone();

    let request = prepare(&shared, &mut active);
    assert_eq!(request.instructions().agent(), shared.instructions.agent());
    assert_eq!(
        active.conversation, original,
        "the hard byte guard is not a soft token trigger"
    );
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 0);
    drop(shared);
    let _ = std::fs::remove_dir_all(directory);
}
#[test]
fn known_window_token_occupancy_triggers_on_128k_and_1m_windows() {
    for (window, exchanges, output_bytes) in [
        (131_072_u32, 3_usize, 110_000_usize),
        (1_000_000, 12, 180_000),
    ] {
        let (shared, _data) = shared_with_data();
        let mut active = context_run();
        active.context_management.window =
            Some(ContextWindow::new(window, ContextWindowSource::Configured).unwrap());
        active.context_management.policy =
            ContextManagementPolicy::new(80, 10, ContextCompactionStrategy::Truncate).unwrap();
        for n in 0..exchanges {
            active
                .conversation
                .extend(context_exchange(&active.run, n, output_bytes));
        }
        let original = active.conversation.clone();
        let before = normal_request(&shared, &active, &turn(), &active.conversation)
            .unwrap_or_else(|_| panic!("request"));
        assert!(
            estimate(&active, &before)
                >= active
                    .context_management
                    .compaction_trigger_tokens(u64::from(window)),
            "{window}"
        );
        let _request = prepare(&shared, &mut active);
        assert_ne!(active.conversation, original, "{window}");
        assert!(active.pending_compaction.is_none());
    }
}
#[test]
fn insufficient_turn_budget_rejects_multichunk_summary_before_dispatch() {
    let (mut shared, _data) = shared_with_data();
    Arc::get_mut(&mut shared)
        .expect("fixture has unique shared owner")
        .limits
        .max_model_turns_per_run = 3;
    let directory = attach_archive(&mut shared, "insufficient-summary-budget");
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(131_072, ContextWindowSource::Configured).expect("window"));
    active.context_management.policy =
        ContextManagementPolicy::new(20, 10, ContextCompactionStrategy::Summarize).expect("policy");
    for n in 0..20 {
        active
            .conversation
            .extend(reasoning_heavy_unknown_exchange(&active.run, n, 40_000));
    }
    active.source_cursor = active.conversation.len();
    assert!(summary_source_chunks(&active.conversation, 24 * 1024).len() > 3);
    let original = active.conversation.clone();

    let result = prepare_context_request(&shared, &mut active, &turn());
    assert!(
        result.is_err(),
        "summary must not start without chunk budget"
    );
    assert_eq!(active.turns_used, 0, "no summary call was dispatched");
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.conversation, original);
    drop(shared);
    let _ = std::fs::remove_dir_all(directory);
}
#[test]
fn truncate_is_immediate_and_preserves_current_task_without_extra_turn() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Truncate);
    let request = prepare(&shared, &mut active);
    assert_eq!(active.conversation.len(), 1);
    assert_eq!(active.turns_used, 0);
    assert!(active.pending_compaction.is_none());
    assert!(request.context_note().contains("method truncate"));
    assert!(request.context_note().contains("omitted without a summary"));
    assert_eq!(
        request.output_budget_bytes(),
        shared.effective_output_budget
    );
    assert!(
        request.max_output_tokens().expect("token reservation")
            < request.output_budget_bytes() as u32
    );
}
#[test]
fn configured_output_cap_is_honored_even_with_an_unknown_window() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active.context_management.window = None;
    active.context_management.max_output_tokens = Some(32_768);
    active.output_limit_recovery_used = true;
    let request = prepare(&shared, &mut active);
    assert_eq!(request.max_output_tokens(), Some(32_768));
    assert!(request.context_note().contains("discarded as incomplete"));
    assert!(active.pending_compaction.is_none());
    active.context_management.max_output_tokens = Some(0);
    assert!(prepare_context_request(&shared, &mut active, &turn()).is_err());
}
#[test]
fn output_limit_notice_is_preserved_with_another_recovery_notice() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active.output_limit_recovery_used = true;
    active.response_recovery_note =
        Some("A previous invocation failed and its partial response was discarded.");
    let request = prepare(&shared, &mut active);
    assert!(request.context_note().contains("Keep responses concise"));
    assert!(
        request
            .context_note()
            .contains("previous invocation failed")
    );
}
#[test]
fn configured_output_headroom_triggers_reduction_below_the_soft_threshold() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Truncate);
    active.context_management.window =
        Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
    active.context_management.max_output_tokens = Some(32_768);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "x".repeat(85_000)).unwrap();
    let before = normal_request(&shared, &active, &turn(), &active.conversation)
        .unwrap_or_else(|_| panic!("normal request"));
    let input = estimate(&active, &before);
    assert!(input < 65_536 * 65 / 100);
    assert!(input + 32_768 > 65_536);
    let request = prepare(&shared, &mut active);
    assert_eq!(request.max_output_tokens(), Some(32_768));
    assert!(estimate(&active, &request) + 32_768 <= 65_536);
    assert_eq!(active.conversation.len(), 1);
}
#[test]
fn below_threshold_does_not_compact() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    known(&mut active, ContextCompactionStrategy::Summarize);
    let original = active.conversation.clone();
    let request = prepare(&shared, &mut active);
    assert!(estimate(&active, &request) < 4096 * 65 / 100);
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
}
#[test]
fn does_not_call_model_with_less_than_the_configured_output_reserve() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    known(&mut active, ContextCompactionStrategy::Truncate);
    let window = 4096_u64;
    let output_reserve = reserve(window);
    let mut original = None;
    for bytes in 1_000..10_000 {
        active.conversation[0] = ModelContextItem::user_text("x".repeat(bytes)).expect("task");
        let request = match normal_request(&shared, &active, &turn(), &active.conversation) {
            Ok(request) => request,
            Err(_) => panic!("request projection should be valid"),
        };
        let input = estimate(&active, &request);
        if input < window && input.saturating_add(output_reserve) > window {
            original = Some(active.conversation.clone());
            break;
        }
    }
    let original = original.expect("task should leave less than the output reserve");

    let terminal = prepare_context_request(&shared, &mut active, &turn())
        .expect_err("must not call with a starved output budget");

    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
}
#[test]
fn summary_candidate_must_leave_generation_headroom_before_commit() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    prepare(&shared, &mut active);
    let summary = "Compact facts.";
    let items = (1_000..50_000)
        .find_map(|bytes| {
            let items = vec![ModelContextItem::user_text("x".repeat(bytes)).unwrap()];
            let request =
                normal_request_with_memory(&shared, &active, &turn(), &items, Some(summary))
                    .ok()?;
            let input = estimate(&active, &request);
            (input < 16_384 && input + reserve(16_384) > 16_384).then_some(items)
        })
        .expect("candidate fits input but not the output reserve");
    active.pending_compaction.as_mut().unwrap().items = items;
    let run = active.run.clone();
    let terminal = ingest_summary(
        &shared,
        &mut active,
        &run,
        stop(summary),
        &mut StreamedPrefix::default(),
    )
    .expect_err("do not commit a candidate that would fail its next request");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(
        terminal.error.as_ref().map(AgentError::message),
        Some(
            "valid context summary cannot fit the configured input and output budget; original conversation preserved"
        )
    );
    assert_eq!(active.conversation, original);
    assert!(active.derived_memory.is_none());
}
#[test]
fn trigger_is_inclusive_and_output_headroom_is_independent() {
    let headroom = nxa_context::compaction_safety_headroom_tokens(1_000_000);
    let output_reserve = reserve(1_000_000);
    assert!(!needs_compaction(
        799_999,
        1_000_000,
        80,
        output_reserve,
        headroom
    ));
    assert!(needs_compaction(
        800_000,
        1_000_000,
        80,
        output_reserve,
        headroom
    ));
    assert!(!needs_compaction(
        926_271,
        1_000_000,
        99,
        output_reserve,
        headroom
    ));
    assert!(needs_compaction(
        926_272,
        1_000_000,
        99,
        output_reserve,
        headroom
    ));
    assert!(needs_compaction(
        975_425,
        1_000_000,
        99,
        output_reserve,
        headroom
    ));
    assert_eq!(reserve(100_000), 25_000);
    assert_eq!(reserve(128_000), 32_000);
}
#[test]
fn summary_request_estimates_its_own_input_and_caps_output_to_available_headroom() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(8192, ContextWindowSource::Configured).expect("window"));
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(900))
            .expect("answer");
    let request = prepare(&shared, &mut active);
    assert!(active.pending_compaction.is_some());
    assert!(
        request
            .context_note()
            .contains("Context window: 8192 tokens")
    );
    assert!(!request.context_note().contains("occupancy"));
    assert!(
        estimate(&active, &request) + u64::from(request.max_output_tokens().expect("output cap"))
            <= 8192
    );
}
#[test]
fn invalid_incomplete_oversized_and_failed_summaries_preserve_conversation() {
    for (events, expected) in [
        (
            stop(&"x".repeat(MAX_MEMORY_BYTES + 1)),
            RunOutcome::LimitReached,
        ),
        (
            vec![ProviderEvent::TextDelta {
                item_key: "partial".to_owned(),
                text: "incomplete".to_owned(),
            }],
            RunOutcome::LimitReached,
        ),
        (
            vec![ProviderEvent::Failed(runtime_error(
                ErrorCategory::Protocol,
                "summary failed",
            ))],
            RunOutcome::Failed,
        ),
    ] {
        let (shared, _data) = shared_with_data();
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        let original = active.conversation.clone();
        active.derived_memory = Some("Previous summary remains.".to_owned());
        prepare(&shared, &mut active);
        assert!(active.pending_compaction.is_some());
        let run = active.run.clone();
        let terminal = ingest_summary(
            &shared,
            &mut active,
            &run,
            events,
            &mut StreamedPrefix::default(),
        )
        .expect_err("must not discard history after summary failure");
        assert_eq!(terminal.outcome, expected);
        if expected == RunOutcome::Failed {
            assert_eq!(
                terminal.error.as_ref().map(AgentError::message),
                Some("summary failed"),
                "the provider failure is not relabelled"
            );
        }
        assert_eq!(active.conversation, original);
        assert_eq!(
            active.derived_memory.as_deref(),
            Some("Previous summary remains.")
        );
        assert_eq!(active.turns_used, 1);
    }
}
#[test]
fn malformed_summary_usage_is_accounted_but_cannot_recalibrate_budgets() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    prepare(&shared, &mut active);
    let original = active.conversation.clone();
    let task_scale = active.token_estimator.scale_millis();
    let summary_scale = active.summary_token_estimator.scale_millis();
    let run = active.run.clone();
    let terminal = ingest_summary(
        &shared,
        &mut active,
        &run,
        vec![ProviderEvent::Usage(Usage::new(
            Some(500_000),
            Some(20),
            UsageFinality::Final,
        ))],
        &mut StreamedPrefix::default(),
    )
    .expect_err("unterminated batch cannot provide a summary");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(
        active.last_usage.as_ref().and_then(Usage::input_tokens),
        Some(500_000)
    );
    assert_eq!(active.token_estimator.scale_millis(), task_scale);
    assert_eq!(active.summary_token_estimator.scale_millis(), summary_scale);
    assert_eq!(active.conversation, original);
}
#[test]
fn provider_usage_and_compaction_telemetry_label_estimates_and_persist_unknowns() {
    let (shared, _data) = shared_with_data();
    let capture = BudgetCapture::default();
    *shared.diagnostic_writer.lock().unwrap() = Some(Box::new(capture.clone()));
    let run = RunId::new("telemetry-run").unwrap();
    let turn = TurnId::new("telemetry-turn").unwrap();
    let usage = Usage::new(Some(120), Some(30), UsageFinality::Final).with_cache(Some(40), Some(5));
    record_provider_usage_telemetry(
        &shared,
        &run,
        &turn,
        nxa_core::ModelRequestPurpose::Task,
        Some(1_000),
        1250,
        &[ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            usage,
            None,
        ))],
    );
    record_provider_usage_telemetry(
        &shared,
        &run,
        &turn,
        nxa_core::ModelRequestPurpose::Summary,
        Some(2_000),
        1250,
        &[],
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    let summary_usage =
        Usage::new(Some(2600), Some(20), UsageFinality::Final).with_cache(Some(900), None);
    prepare(&shared, &mut active);
    ingest_summary(
        &shared,
        &mut active,
        &run,
        vec![
            ProviderEvent::TextDelta {
                item_key: "summary".into(),
                text: "Telemetry summary.".into(),
            },
            ProviderEvent::TurnFinished(TurnFinished::new(FinishReason::Stop, summary_usage, None)),
        ],
        &mut StreamedPrefix::default(),
    )
    .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error));
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert_eq!(log.matches("provider usage telemetry").count(), 2);
    assert!(log.contains("purpose=Task input_tokens=120 output_tokens=30 cache_read_input_tokens=40 cache_write_input_tokens=5"));
    assert!(log.contains("purpose=Summary input_tokens=unknown output_tokens=unknown cache_read_input_tokens=unknown cache_write_input_tokens=unknown"));
    assert!(log.contains("estimated_input_tokens=1250 estimate_scale_millis=1250 estimate_measurement=heuristic_not_provider_usage"));
    assert!(log.contains("provider_usage_measurement=provider_reported_or_unknown"));
    let telemetry = log
        .lines()
        .find(|line| line.contains("compaction telemetry"))
        .expect("compaction telemetry line");
    for field in [
        "method=summarize",
        "chunk_count=",
        "retry_count=",
        "summary_latency_ms=",
        "before_estimated_input_tokens=",
        "after_estimated_input_tokens=",
        "retained_bytes=",
        "estimate_measurement=heuristic_not_provider_usage",
    ] {
        assert!(telemetry.contains(field), "missing {field}: {telemetry}");
    }
}
#[test]
fn empty_summary_recovery_respects_cancellation_deadline_and_turn_budget() {
    for cause in [0, 1, 2] {
        let (shared, _data) = shared_with_data();
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        let original = active.conversation.clone();
        prepare(&shared, &mut active);
        match cause {
            0 => active.token.cancel(),
            1 => active.deadline = StdInstant::now() - Duration::from_millis(1),
            _ => active.turns_used = shared.limits.max_model_turns_per_run - 1,
        }
        let run = active.run.clone();
        let terminal = ingest_summary(
            &shared,
            &mut active,
            &run,
            stop(" "),
            &mut StreamedPrefix::default(),
        )
        .expect_err("no retry without a remaining budget");
        assert_eq!(
            terminal.outcome,
            if cause == 0 {
                RunOutcome::Cancelled
            } else {
                RunOutcome::LimitReached
            }
        );
        assert_eq!(active.conversation, original);
        assert!(active.derived_memory.is_none());
    }
}
#[test]
fn cancellation_deadline_and_turn_budget_never_commit_a_staged_summary() {
    for cause in [0, 1, 2] {
        let (shared, _data) = shared_with_data();
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        let original = active.conversation.clone();
        prepare(&shared, &mut active);
        match cause {
            0 => active.token.cancel(),
            1 => active.deadline = StdInstant::now() - Duration::from_millis(1),
            _ => active.turns_used = shared.limits.max_model_turns_per_run,
        }
        let run = active.run.clone();
        let terminal = ingest_summary(
            &shared,
            &mut active,
            &run,
            stop("Do not commit."),
            &mut StreamedPrefix::default(),
        )
        .expect_err("terminal");
        assert_eq!(
            terminal.outcome,
            if cause == 0 {
                RunOutcome::Cancelled
            } else {
                RunOutcome::LimitReached
            }
        );
        assert_eq!(active.conversation, original);
        assert!(active.derived_memory.is_none());
        assert_eq!(
            active
                .last_usage
                .expect("failed request usage counted")
                .input_tokens(),
            Some(2600)
        );
    }
}
#[test]
fn provider_cancellation_timeout_and_resource_limit_preserve_primary_cause() {
    for category in [
        ErrorCategory::Cancelled,
        ErrorCategory::Timeout,
        ErrorCategory::ResourceLimit,
    ] {
        let (shared, _data) = shared_with_data();
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        prepare(&shared, &mut active);
        let original = active.conversation.clone();
        let run = active.run.clone();
        let events = vec![
            ProviderEvent::Usage(Usage::new(Some(500), Some(2), UsageFinality::Final)),
            ProviderEvent::Failed(runtime_error(category, "primary cause")),
        ];
        let terminal = ingest_summary(
            &shared,
            &mut active,
            &run,
            events,
            &mut StreamedPrefix::default(),
        )
        .expect_err("terminal");
        assert_eq!(terminal.error.expect("typed cause").category(), category);
        assert_eq!(active.conversation, original);
        assert_eq!(
            active.last_usage.expect("failure usage").input_tokens(),
            Some(500)
        );
    }
}
#[test]
fn final_available_turn_preserves_history_without_spending_it_on_summary() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    let original = active.conversation.clone();
    active.turns_used = shared.limits.max_model_turns_per_run - 1;
    let terminal = prepare_context_request(&shared, &mut active, &turn())
        .expect_err("summary turn unavailable");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, shared.limits.max_model_turns_per_run - 1);
    assert_eq!(active.conversation, original);
}
#[test]
fn synthetic_context_pressure_covers_92k_64k_and_32k_runtime_windows() {
    for window in [94_208_u32, 65_536, 32_768] {
        let (shared, _data) = shared_with_data();
        let mut active = context_run();
        known(&mut active, ContextCompactionStrategy::Truncate);
        active.context_management.window =
            Some(ContextWindow::new(window, ContextWindowSource::Configured).expect("window"));
        let output_bytes = window as usize * 2 / 3;
        let mut calls = Vec::new();
        let mut results = Vec::new();
        for n in 0..3 {
            let mut exchange = context_exchange(&active.run, n, output_bytes);
            if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
                *outcome = ToolOutcome::new(
                    ExecutionStatus::Succeeded,
                    EffectState::Unknown,
                    Evidence::HostObserved,
                    "x".repeat(output_bytes),
                    false,
                )
                .unwrap();
            }
            results.push(exchange.pop().expect("tool result"));
            calls.extend(exchange);
        }
        active.conversation.extend(calls);
        active.conversation.extend(results);
        let original = active.conversation.clone();
        let request = prepare(&shared, &mut active);
        assert_eq!(
            active.conversation, original,
            "{window}: source stays unchanged"
        );
        assert!(context_calls_are_paired(request.conversation()), "{window}");
        assert!(
            estimate(&active, &request) + reserve(u64::from(window)) <= u64::from(window),
            "{window}: projected request retains the standard output reserve"
        );
        assert!(
            request
                .conversation()
                .iter()
                .filter(|item| matches!(
                    item,
                    ModelContextItem::ToolResult { outcome, .. }
                        if outcome.content().contains("nxa model-context projection")
                ))
                .count()
                >= 3,
            "{window}: the oversized latest group receives bounded model-only previews"
        );
    }
}
#[test]
fn dense_input_calibration_can_trigger_headroom_reduction_below_threshold() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Truncate);
    active.context_management.policy =
        ContextManagementPolicy::new(99, 10, ContextCompactionStrategy::Truncate).expect("policy");
    let request = normal_request(&shared, &active, &turn(), &active.conversation)
        .unwrap_or_else(|terminal| panic!("request: {:?}", terminal.error));
    active.input_estimate = estimated_input_tokens(&request);
    calibrate_estimate(
        &mut active,
        &[ProviderEvent::Usage(Usage::new(
            Some(3000),
            None,
            UsageFinality::Final,
        ))],
    );
    assert!(estimate(&active, &request) > TokenEstimator::default().estimate(&request));
    assert!(estimate(&active, &request) < 4096 * 99 / 100);
    assert!(estimate(&active, &request) + reserve(4096) > 4096);
    prepare(&shared, &mut active);
    assert_eq!(active.conversation.len(), 1);
}
#[tokio::test]
async fn rejected_completed_cache_replacement_preserves_uncertain_same_session_effects() {
    let provider = Arc::new(Scripted {
        requests: StdMutex::new(Vec::new()),
        script: StdMutex::new(VecDeque::new()),
    });
    let mut limits = Limits::m0_test();
    limits.retained_context_items = 3;
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider,
        Vec::new(),
    );
    let mut active = context_run();
    active
        .conversation
        .extend(context_exchange(&active.run, 0, 10));
    active
        .conversation
        .push(ModelContextItem::assistant_text("final-answer", "answer").expect("answer"));
    active.inherited_history = true;
    let mut uncertain = vec![ModelContextItem::user_text("uncertain earlier task").expect("user")];
    let mut exchange = context_exchange(&active.run, 1, 10);
    if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            "unknown effect",
            false,
        )
        .expect("outcome");
    }
    uncertain.extend(exchange);
    let run = active.run.clone();
    {
        let mut state = runtime.shared.state.lock().await;
        state.history.push_back(RetainedExchange {
            session: active.session.clone(),
            items: uncertain.clone(),
            derived_memory: None,
        });
        state.history.push_back(RetainedExchange {
            session: active.session.clone(),
            items: vec![ModelContextItem::user_text("stale certain source").expect("user")],
            derived_memory: None,
        });
        state.active = Some(active);
    }
    runtime.finish_run(&run, RunOutcome::Completed, None).await;
    let state = runtime.shared.state.lock().await;
    assert_eq!(state.history.len(), 1);
    assert_eq!(state.history[0].items, uncertain);
}
#[test]
fn unknown_summary_window_reserves_continuation_headers() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.summary_context_management = Some(Default::default());
    let budget = preferred_summary_chunk_budget(&shared, &active, &turn())
        .unwrap_or_else(|terminal| panic!("budget failed: {:?}", terminal.error));
    assert!(budget > 3 * SUMMARY_ITEM_BYTES);
    let mut chunk = "😀".repeat(budget / 4);
    chunk.push_str(&"x".repeat(budget - chunk.len()));
    assert!(matches!(
        summary_request(&shared, &active, &turn(), &chunk, None),
        Ok(Some(_))
    ));
    // An oversized full probe must indicate non-fit to both foreground
    // and optional background callers, not terminate the run.
    chunk.push_str(&"x".repeat(512));
    assert!(matches!(
        summary_request(&shared, &active, &turn(), &chunk, None),
        Ok(None)
    ));
}
#[test]
fn ordinary_invalid_input_does_not_trigger_overflow_split() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    let run = active.run.clone();
    let _request = prepare(&shared, &mut active);
    let error = AgentError::new(
        ErrorCategory::InvalidInput,
        "provider request was rejected",
        nxa_core::RetryGuidance::DoNotRetry,
    )
    .unwrap();
    let terminal = match ingest_summary(
        &shared,
        &mut active,
        &run,
        vec![ProviderEvent::Failed(error)],
        &mut StreamedPrefix::default(),
    ) {
        Ok(_) => panic!("ordinary invalid input must not be retried"),
        Err(terminal) => terminal,
    };
    assert_eq!(terminal.outcome, RunOutcome::Failed);
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
    for (message, expected) in [
        ("provider request was rejected", false),
        ("provider request body is too large", true),
        ("provider request headers are too large", false),
        ("provider response is too large", false),
        ("output token limit exceeded", false),
        ("context_length_exceeded", true),
    ] {
        let error = AgentError::new(
            ErrorCategory::InvalidInput,
            message,
            nxa_core::RetryGuidance::DoNotRetry,
        )
        .unwrap();
        assert_eq!(
            summary_request_overflow_error(&error),
            expected,
            "{message}"
        );
    }
}
