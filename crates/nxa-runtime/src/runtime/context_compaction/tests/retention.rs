use super::*;

#[test]
fn read_only_plan_excludes_task_tools_from_every_tool_view() {
    let runtime = task_tool_runtime(true, false);
    let mut active = context_run();
    active.read_only = true;
    let (request, enabled, metrics) = request_tool_views(&runtime.shared, &active);
    let expected: &[&str] = if cfg!(all(unix, feature = "session-tasks-internal")) {
        &["host_read", "delegate_start", "host_write"]
    } else {
        &[
            "host_read",
            "task",
            "delegate_start",
            "host_exec",
            "host_write",
        ]
    };
    let enabled_names: Vec<&str> = enabled.iter().map(String::as_str).collect();
    let definitions: Vec<&str> = request
        .tool_definitions()
        .iter()
        .map(|spec| spec.id().name())
        .collect();
    assert_eq!(enabled_names.as_slice(), expected);
    assert_eq!(definitions.as_slice(), expected);
    assert_eq!(metrics, definition_metrics(&request));
    assert_eq!(metrics.1, expected.len());
}
#[test]
fn normal_task_session_keeps_tools_order_and_helper_schema_metrics() {
    let runtime = task_tool_runtime(true, true);
    let mut active = context_run();
    active.allow_helper_edits = true;
    let (request, enabled, metrics) = request_tool_views(&runtime.shared, &active);
    let expected = [
        "host_read",
        "task",
        "delegate_start",
        "host_exec",
        "host_write",
    ];
    let enabled_names: Vec<&str> = enabled.iter().map(String::as_str).collect();
    let definitions: Vec<&str> = request
        .tool_definitions()
        .iter()
        .map(|spec| spec.id().name())
        .collect();
    assert_eq!(enabled_names.as_slice(), expected.as_slice());
    assert_eq!(definitions.as_slice(), expected.as_slice());
    let helper = request
        .tool_definitions()
        .iter()
        .find(|spec| spec.id().name() == "delegate_start")
        .expect("delegate_start definition");
    assert_eq!(helper.description(), "writable Helper startup schema");
    assert_eq!(
        helper.input_schema_json(),
        r#"{"type":"object","properties":{"files":{"type":"array","items":{"type":"string"}}}}"#
    );
    assert_eq!(metrics, definition_metrics(&request));
    assert_eq!(metrics.1, expected.len());

    let mut child = context_run();
    child.child_follow_up = true;
    let (child_request, child_enabled, child_metrics) = request_tool_views(&runtime.shared, &child);
    assert!(child_enabled.is_empty());
    assert!(child_request.tool_definitions().is_empty());
    assert_eq!(child_metrics, (0, 0));
}
#[test]
fn read_only_session_without_registered_task_tool_keeps_existing_tools() {
    let runtime = task_tool_runtime(false, false);
    let mut active = context_run();
    active.read_only = true;
    let (request, enabled, metrics) = request_tool_views(&runtime.shared, &active);
    let expected = ["host_read", "delegate_start", "host_exec", "host_write"];
    let enabled_names: Vec<&str> = enabled.iter().map(String::as_str).collect();
    let definitions: Vec<&str> = request
        .tool_definitions()
        .iter()
        .map(|spec| spec.id().name())
        .collect();
    assert_eq!(enabled_names.as_slice(), &expected);
    assert_eq!(definitions.as_slice(), &expected);
    assert_eq!(metrics, definition_metrics(&request));
    assert_eq!(metrics.1, expected.len());
}
#[test]
fn old_large_outputs_stay_full_for_normal_requests() {
    for window in [None, Some(1_048_576)] {
        let (shared, mut data) = shared_with_data();
        let mut active = context_run();
        active.context_management.window = window
            .map(|tokens| ContextWindow::new(tokens, ContextWindowSource::Configured).unwrap());
        active.context_management.max_output_tokens = Some(4096);
        let mut old = context_exchange(&active.run, 0, 131_072);
        if let ModelContextItem::AssistantCall { reasoning, .. } = &mut old[0] {
            *reasoning = Some("required provider reasoning".into());
        }
        if let ModelContextItem::ToolResult { outcome, .. } = &mut old[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Failed,
                EffectState::Unknown,
                Evidence::HostObserved,
                "Deprecated warning\n".repeat(7000),
                true,
            )
            .unwrap();
        }
        active.conversation.extend(old);
        let latest = context_exchange(&active.run, 1, 8192);
        active.conversation.extend(latest);
        let original = active.conversation.clone();
        let cursor = active.source_cursor;
        let request = prepare(&shared, &mut active);
        assert_eq!(
            request.conversation(),
            original,
            "a complete capture must not change when a newer group arrives"
        );
        assert_eq!(request.max_output_tokens(), Some(4096));
        assert_eq!(
            active.conversation, original,
            "source records are not shortened"
        );
        assert_eq!(active.source_cursor, cursor);
        assert!(active.pending_compaction.is_none());
        assert_eq!(active.turns_used, 0, "normal turns spend no summary calls");
        assert!(
            data.try_recv().is_err(),
            "a normal request is not a committed history reduction"
        );
    }
}
#[test]
fn eager_output_previews_do_not_rewrite_opaque_continuation_requests() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active
        .conversation
        .extend(context_exchange(&active.run, 0, 131_072));
    active
        .conversation
        .extend(context_exchange(&active.run, 1, 32));
    active.continuation =
        Some(ContinuationData::new("test-adapter", "profile", b"opaque".to_vec()).unwrap());
    let original = active.conversation.clone();
    let request = prepare(&shared, &mut active);
    assert_eq!(request.conversation(), original);
    assert_eq!(request.continuation(), active.continuation.as_ref());
    assert_eq!(active.conversation, original);
}
#[test]
fn emergency_previews_still_use_original_output_truncation_provenance() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(8192, ContextWindowSource::Configured).unwrap());
    for n in 0..2 {
        let mut exchange = context_exchange(&active.run, n, 16_384);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Failed,
                EffectState::Unknown,
                Evidence::HostObserved,
                "x".repeat(16_384),
                false,
            )
            .unwrap();
        }
        active.conversation.extend(exchange);
    }
    let original = active.conversation.clone();
    let request = prepare(&shared, &mut active);
    let mut projected_results = 0;
    for item in request.conversation() {
        if let ModelContextItem::ToolResult { outcome, .. } = item {
            assert!(outcome.is_truncated());
            assert!(
                outcome
                    .content()
                    .contains("original_output_truncated=false")
            );
            assert!(!outcome.content().contains("original_output_truncated=true"));
            projected_results += 1;
        }
    }
    assert_eq!(projected_results, 2);
    assert!(estimate(&active, &request) + reserve(8192) <= 8192);
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
}
#[test]
fn normal_requests_do_not_rewrite_prior_tool_output() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active
        .conversation
        .extend(context_exchange(&active.run, 0, 131_072));
    let mut previous = active.conversation.clone();
    for n in 1..=12 {
        active
            .conversation
            .extend(context_exchange(&active.run, n, 256));
        let request = prepare(&shared, &mut active);
        assert_eq!(
            &request.conversation()[..previous.len()],
            previous.as_slice(),
            "each normal request must keep the accepted prefix intact"
        );
        previous = request.conversation().to_vec();
    }
    assert_eq!(active.turns_used, 0);
}
#[test]
fn reduction_selection_uses_original_sizes_and_keeps_pinned_groups() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    active.context_management.window =
        Some(ContextWindow::new(65_536, ContextWindowSource::Configured).unwrap());
    active.context_management.policy =
        ContextManagementPolicy::new(40, 20, ContextCompactionStrategy::Truncate).unwrap();
    for n in 0..4 {
        let mut group = context_exchange(&active.run, n, if n == 1 { 131_072 } else { 32 });
        if let ModelContextItem::AssistantCall { reasoning, .. } = &mut group[0] {
            *reasoning = match n {
                0 => Some("r".repeat(64_000)),
                2 => Some("still useful context ".repeat(600)),
                _ => None,
            };
        }
        if n == 1
            && let ModelContextItem::ToolResult { outcome, .. } = &mut group[1]
        {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Failed,
                EffectState::Unknown,
                Evidence::HostObserved,
                "x".repeat(131_072),
                true,
            )
            .unwrap();
        }
        active.conversation.extend(group);
    }
    // Without age-based output projections the pinned 128 KiB result cannot
    // be shortened for a candidate estimate, so every removable group is
    // selected while the latest exchange stays.
    let mut expected = active.conversation.clone();
    expected.drain(1..3);
    expected.drain(3..5);
    let request = prepare(&shared, &mut active);
    assert_eq!(
        active.conversation, expected,
        "selection removes eligible groups and never splits the pinned unknown-effect group"
    );
    assert!(
        !request.conversation().iter().any(|item| matches!(item,
            ModelContextItem::AssistantCall { call, .. } if call.call().as_str() == "call-2")),
        "the removed group is absent from the model view"
    );
    assert!(request.conversation().iter().any(|item| matches!(item,
        ModelContextItem::AssistantCall { call, .. } if call.call().as_str() == "call-1")));
    assert!(request.conversation().iter().any(|item| matches!(item,
        ModelContextItem::ToolResult { call, outcome, .. }
            if call.as_str() == "call-1" && outcome.effect() == EffectState::Unknown)));
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.turns_used, 0);
}
#[test]
fn summary_acceptance_uses_request_previews_without_rewriting_recent_sources() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(8192, ContextWindowSource::Configured).unwrap());
    active.context_management.max_output_tokens = Some(4096);
    for n in 0..3 {
        active
            .conversation
            .extend(context_exchange(&active.run, n, 5000));
    }
    let recent = active.conversation[active.history_len..].to_vec();
    let summary = "Earlier work completed.";
    let candidate = normal_request_with_memory(&shared, &active, &turn(), &recent, Some(summary))
        .unwrap_or_else(|_| panic!("candidate"));
    assert!(estimate(&active, &candidate) + 4096 > 8192);
    active.pending_compaction = Some(PendingCompaction {
        items: recent.clone(),
        snapshot_len: active.conversation.len(),
        history_len: 0,
        removed: active.history_len,
        summary_chunks: Vec::new(),
        summary_index: 0,
        summary_memory: None,
        summary_in_flight: true,
        summary_retry_depth: 0,
        no_progress_retry_used: false,
        overflow_retry_used: false,
        summary_started_at: None,
        summary_chunk_count: 1,
        summary_retry_count: 0,
        summary_map: false,
    });
    active.turns_used = 1;
    active.input_estimate = 10_000;
    let run = active.run.clone();
    assert_eq!(
        ingest_summary(
            &shared,
            &mut active,
            &run,
            stop(summary),
            &mut StreamedPrefix::default(),
        )
        .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    assert_eq!(active.conversation, recent);
    let request = normal_request(&shared, &active, &turn(), &active.conversation)
        .unwrap_or_else(|_| panic!("normal request"));
    let projected = preview_request_for_headroom(&active, request, 8192, 4096)
        .unwrap_or_else(|_| panic!("preview"));
    assert!(estimate(&active, &projected) + 4096 <= 8192);
    assert!(projected.conversation().iter().any(|item| matches!(item,
        ModelContextItem::ToolResult { outcome, .. } if outcome.is_truncated())));
    assert_eq!(active.conversation, recent);
}
#[test]
fn protected_context_floor_uses_output_previews_before_skipping_summary() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.context_management.window =
        Some(ContextWindow::new(8192, ContextWindowSource::Configured).unwrap());
    for n in 0..3 {
        active.conversation.extend(context_exchange(
            &active.run,
            n,
            if n == 2 { 20_000 } else { 5000 },
        ));
    }
    let original = active.conversation.clone();

    let request = prepare(&shared, &mut active);

    assert!(active.pending_compaction.is_some());
    assert_eq!(active.turns_used, 1, "summary request was dispatched");
    assert_eq!(active.conversation, original, "source context stays intact");
    assert!(matches!(
        request.conversation().last(),
        Some(ModelContextItem::UserText(text)) if text.as_str() == SUMMARY_REQUEST
    ));

    let stage = active.pending_compaction.as_ref().unwrap();
    let minimum = normal_request_with_memory(&shared, &active, &turn(), &stage.items, None)
        .unwrap_or_else(|_| panic!("minimum protected projection"));
    assert!(estimate(&active, &minimum) + reserve(8192) > 8192);
    let previewed = preview_request_for_headroom(&active, minimum, 8192, reserve(8192))
        .unwrap_or_else(|_| panic!("protected projection with output previews"));
    assert!(estimate(&active, &previewed) + reserve(8192) <= 8192);
    assert!(previewed.conversation().iter().any(|item| matches!(
        item,
        ModelContextItem::ToolResult { outcome, .. } if outcome.is_truncated()
    )));
}
#[test]
fn summary_provider_failure_keeps_its_original_cause() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    roomy_summary_budget(&mut active);
    let original = active.conversation.clone();
    let run = active.run.clone();
    prepare(&shared, &mut active);
    let events = vec![
        ProviderEvent::Retrying {
            attempt: 7,
            max_attempts: 7,
            delay_seconds: 60,
            category: ErrorCategory::RateLimited,
        },
        ProviderEvent::Failed(
            AgentError::new(
                ErrorCategory::RateLimited,
                "provider rate limit reached",
                RetryGuidance::RetryAfterBackoff,
            )
            .expect("static safe provider error"),
        ),
    ];
    let terminal = ingest_summary(
        &shared,
        &mut active,
        &run,
        events,
        &mut StreamedPrefix::default(),
    )
    .expect_err("a failed provider request must stop the summary stage");
    assert_eq!(terminal.outcome, RunOutcome::Failed);
    let error = terminal.error.expect("original cause is retained");
    assert_eq!(error.category(), ErrorCategory::RateLimited);
    assert_eq!(error.message(), "provider rate limit reached");
    assert_eq!(active.conversation, original);
}
#[test]
fn summary_retry_does_not_mask_continuation_or_missing_streamed_text() {
    for reason in [
        FinishReason::Stop,
        FinishReason::Incomplete,
        FinishReason::OutputLimit,
    ] {
        for continuation in [false, true] {
            let (shared, _data) = shared_with_data();
            let mut active = loaded_history(ContextCompactionStrategy::Summarize);
            let original = active.conversation.clone();
            prepare(&shared, &mut active);
            let run = active.run.clone();
            let mut prefix = StreamedPrefix::default();
            if !continuation {
                prefix
                    .text
                    .insert("summary".to_owned(), "Already streamed text.".to_owned());
            }
            let events = vec![ProviderEvent::TurnFinished(TurnFinished::new(
                reason,
                Usage::new(Some(100), Some(219), UsageFinality::Final),
                continuation.then(|| {
                    ContinuationData::new("test-adapter", "profile", b"opaque".to_vec()).unwrap()
                }),
            ))];
            ingest_summary(&shared, &mut active, &run, events, &mut prefix)
                .expect_err("not a safely retryable summary");
            assert!(active.pending_compaction.is_none());
            assert_eq!(active.turns_used, 1);
            assert_eq!(active.conversation, original);
            assert!(active.derived_memory.is_none());
        }
    }
}
#[test]
fn newest_exchange_pending_calls_and_uncertain_evidence_remain_pinned() {
    for uncertain in [false, true] {
        let (shared, _data) = shared_with_data();
        let mut active = context_run();
        known(&mut active, ContextCompactionStrategy::Truncate);
        for n in 0..3 {
            active
                .conversation
                .extend(context_exchange(&active.run, n, 2000));
        }
        if uncertain
            && let ModelContextItem::ToolResult { outcome, .. } = &mut active.conversation[2]
        {
            *outcome = ToolOutcome::new(
                ExecutionStatus::TimedOut,
                EffectState::Unknown,
                Evidence::Uncertain,
                "x".repeat(2000),
                false,
            )
            .expect("outcome");
        }
        let newest = active.conversation[5..].to_vec();
        let pending = context_exchange(&active.run, 3, 1).remove(0);
        active.conversation.push(pending.clone());
        let original = active.conversation.clone();
        let result = prepare_context_request(&shared, &mut active, &turn());
        if uncertain {
            assert!(result.is_ok());
            assert_eq!(&active.conversation[..3], &original[..3]);
            assert_eq!(&active.conversation[3..5], newest);
            assert_eq!(active.conversation.last(), Some(&pending));
            assert_eq!(active.conversation.len(), original.len() - 2);
        } else {
            assert!(result.is_ok());
            assert_eq!(&active.conversation[1..3], newest);
            assert_eq!(active.conversation.last(), Some(&pending));
            let pinned = active.conversation.clone();
            for _ in 0..3 {
                prepare(&shared, &mut active);
            }
            assert_eq!(active.conversation, pinned);
            assert!(active.pending_compaction.is_none());
        }
    }
}
#[test]
fn oversized_latest_parallel_group_has_emergency_output_previews() {
    for strategy in [
        ContextCompactionStrategy::Truncate,
        ContextCompactionStrategy::Summarize,
    ] {
        let (shared, _data) = shared_with_data();
        let mut active = context_run();
        known(&mut active, strategy);
        let mut calls = Vec::new();
        let mut results = Vec::new();
        for n in 0..3 {
            let mut exchange = context_exchange(&active.run, n, 16_000);
            if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
                *outcome = ToolOutcome::new(
                    ExecutionStatus::Succeeded,
                    EffectState::Unknown,
                    Evidence::HostObserved,
                    "x".repeat(16_000),
                    false,
                )
                .unwrap();
            }
            results.push(exchange.pop().unwrap());
            calls.extend(exchange);
        }
        active.conversation.extend(calls);
        active.conversation.extend(results);
        let original = active.conversation.clone();
        let request = prepare(&shared, &mut active);
        assert_eq!(active.conversation, original);
        assert!(active.pending_compaction.is_none());
        assert!(context_calls_are_paired(request.conversation()));
        assert_eq!(&request.conversation()[..4], &original[..4]);
        assert!(estimate(&active, &request) + reserve(4096) <= 4096);
        for item in &request.conversation()[4..] {
            let ModelContextItem::ToolResult { outcome, .. } = item else {
                panic!("result missing")
            };
            assert_eq!(outcome.effect(), EffectState::Unknown);
            assert!(outcome.is_truncated());
            assert_eq!(
                outcome
                    .content()
                    .matches("nxa model-context projection")
                    .count(),
                1
            );
        }
        // Non-output payloads remain protected even when previews cannot
        // provide enough room. Failure must not rewrite execution records.
        if let ModelContextItem::AssistantCall { reasoning, .. } = &mut active.conversation[1] {
            *reasoning = Some("required reasoning".repeat(1000));
        }
        let protected = active.conversation.clone();
        assert!(prepare_context_request(&shared, &mut active, &turn()).is_err());
        assert_eq!(active.conversation, protected);
    }
}
#[test]
fn pinned_exec_output_is_projected_without_rewriting_execution_records() {
    let (shared, _data) = shared_with_data();
    let mut active = context_run();
    known(&mut active, ContextCompactionStrategy::Summarize);
    for n in 0..3 {
        active
            .conversation
            .extend(context_exchange(&active.run, n, 32));
        if let Some(ModelContextItem::ToolResult { outcome, .. }) = active.conversation.last_mut() {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::Unknown,
                Evidence::HostObserved,
                if n == 0 {
                    "x".repeat(16_000)
                } else {
                    "command completed".to_owned()
                },
                false,
            )
            .unwrap();
        }
    }
    let original = active.conversation.clone();
    let full = normal_request(&shared, &active, &turn(), &original)
        .unwrap_or_else(|terminal| panic!("request failed: {:?}", terminal.error));
    assert!(estimate(&active, &full) > 4096);
    let request = prepare(&shared, &mut active);
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
    assert_eq!(&request.conversation()[5..], &original[5..]);
    assert!(context_calls_are_paired(request.conversation()));
    assert!(estimate(&active, &request) + u64::from(request.max_output_tokens().unwrap()) <= 4096);
    let ModelContextItem::ToolResult { outcome, .. } = &request.conversation()[2] else {
        panic!("expected projected outcome");
    };
    assert_eq!(outcome.effect(), EffectState::Unknown);
    assert_eq!(outcome.evidence(), Evidence::HostObserved);
    assert!(outcome.is_truncated());
    assert!(
        outcome
            .content()
            .contains("Unknown effects remain unresolved")
    );
}
#[test]
fn opaque_continuation_is_not_discarded_to_compact() {
    let (shared, _data) = shared_with_data();
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.continuation = Some(
        ContinuationData::new("test-adapter", "profile", b"opaque".to_vec()).expect("continuation"),
    );
    let original = active.conversation.clone();
    let _ = prepare_context_request(&shared, &mut active, &turn());
    assert_eq!(active.conversation, original);
    assert!(active.pending_compaction.is_none());
    assert!(active.continuation.is_some());
}
#[tokio::test]
async fn oversized_completed_exchange_does_not_resurrect_compacted_cached_sources() {
    let provider = Arc::new(Scripted {
        requests: StdMutex::new(Vec::new()),
        script: StdMutex::new(vec![stop("next answer")].into()),
    });
    let mut limits = Limits::m0_test();
    limits.retained_context_items = 3;
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let mut active = context_run();
    known(&mut active, ContextCompactionStrategy::Truncate);
    let source = vec![
        ModelContextItem::user_text("old cached task").expect("user"),
        ModelContextItem::assistant_text("old-source", "compacted source must not reappear")
            .expect("answer"),
    ];
    let mut conversation = source.clone();
    conversation.extend(active.conversation.clone());
    conversation.extend(context_exchange(&active.run, 0, 10));
    active.conversation = conversation;
    active.history_len = source.len();
    active.inherited_history = true;
    let run = active.run.clone();
    let session = active.session.clone();
    assert!(compact_context(&mut active, 3).is_ok());
    assert_eq!(
        active.conversation.len(),
        3,
        "request fits its context bound"
    );
    assert_eq!(active.history_len, 0);
    active.conversation.push(
        ModelContextItem::assistant_text("final-answer", "completed answer").expect("answer"),
    );
    assert_eq!(
        active.conversation.len(),
        4,
        "final answer prevents cache admission"
    );
    {
        let mut state = runtime.shared.state.lock().await;
        state.history.push_back(RetainedExchange {
            session: session.clone(),
            items: source,
            derived_memory: None,
        });
        state.active = Some(active);
    }
    runtime.finish_run(&run, RunOutcome::Completed, None).await;
    {
        let state = runtime.shared.state.lock().await;
        assert!(
            state.history.is_empty(),
            "rejected cache replacement must invalidate stale certain sources"
        );
        assert!(
            state
                .history_omissions
                .iter()
                .any(|omission| omission.session == session && omission.removed_items > 0)
        );
    }
    while streams.control.try_recv().is_ok() {}
    while streams.data.try_recv().is_ok() {}
    submit_and_finish(&runtime, &mut streams, session.as_str(), "next-task").await;
    let requests = provider.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].conversation().iter().any(|item| matches!(item, ModelContextItem::AssistantText { text, .. } if text.as_str().contains("compacted source"))));
    assert!(requests[0].context_note().contains("omitted"));
}
