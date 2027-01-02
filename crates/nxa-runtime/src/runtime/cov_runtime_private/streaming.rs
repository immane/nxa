use super::*;

#[test]
fn provisional_retention_enforces_byte_ceilings() {
    let mut bytes = StreamedPrefix::default();
    assert!(record_provisional(&mut bytes, 4, 4));
    assert!(!record_provisional(&mut bytes, 1, 4));
    assert_eq!(bytes.retained_bytes, 4);

    let mut identities = StreamedPrefix::default();
    assert!(record_identity(
        &mut identities,
        PROVISIONAL_STREAM_BYTE_CAPACITY
    ));
    assert!(!record_identity(&mut identities, 1));
}
#[test]
fn control_outbox_bounds_reserve_one_terminal_slot_and_bytes() {
    assert!(control_outbox_fits(
        CONTROL_OUTBOX_EVENT_LIMIT - 1,
        CONTROL_OUTBOX_BYTE_LIMIT - CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES,
        CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES,
        true,
    ));
    assert!(!control_outbox_fits(
        CONTROL_OUTBOX_EVENT_LIMIT - 1,
        CONTROL_OUTBOX_BYTE_LIMIT - CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES,
        1,
        false,
    ));
    assert!(!control_outbox_fits(CONTROL_OUTBOX_EVENT_LIMIT, 0, 1, true,));
}
/// The terminal reserve can always hold the largest representable
/// terminal, so outbox exhaustion by non-terminal events can never strand
/// a run without its `RunFinished` while the consumer remains attached.
#[test]
fn largest_terminal_fits_the_reserved_outbox_capacity() {
    let message = "m".repeat(nxa_core::error::MAX_MESSAGE_LEN);
    let error = |category| {
        AgentError::new(category, message.clone(), RetryGuidance::DoNotRetry)
            .expect("maximum safe message builds")
    };
    let terminal = RunFinished::new(
        RunOutcome::LimitReached,
        PersistenceState::SaveFailed,
        Some(error(ErrorCategory::Internal)),
    )
    .expect("terminal builds")
    .with_error(error(ErrorCategory::ResourceLimit));
    let event = RunEvent::new(
        SessionId::new("sess-max-terminal").expect("valid"),
        RunId::new("run-max-terminal").expect("valid"),
        u64::MAX,
        EventPayload::RunFinished(terminal),
    );
    let bytes = control_event_bytes(&event);
    assert!(bytes <= CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES, "{bytes}");
    assert!(control_outbox_fits(
        CONTROL_OUTBOX_EVENT_LIMIT - 1,
        CONTROL_OUTBOX_BYTE_LIMIT - CONTROL_OUTBOX_TERMINAL_RESERVE_BYTES,
        bytes,
        true,
    ));
}
#[test]
fn configured_event_capacities_are_the_effective_channel_bounds() {
    let mut limits = Limits::m0_test();
    limits.event_data_capacity = 3;
    limits.event_control_capacity = 2;
    let (runtime, _) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    assert_eq!(runtime.shared.data_tx.capacity(), 3);
    assert_eq!(runtime.shared.control_tx.capacity(), 2);
}
#[test]
fn context_projection_prunes_oldest_complete_exchanges_and_bounds_active_memory() {
    let mut active = context_run();
    for n in 0..200 {
        active
            .conversation
            .extend(context_exchange(&active.run, n, 1));
        assert!(compact_context(&mut active, 256).is_ok());
        assert!(active.conversation.len() <= 256);
    }
    assert_eq!(active.conversation.len(), 255);
    assert!(
        matches!(&active.conversation[0], ModelContextItem::UserText(text) if text.as_str() == "current task")
    );
    assert!(
        matches!(&active.conversation[1], ModelContextItem::AssistantCall { provider_ref, .. } if provider_ref.as_str() == "reference-73")
    );
    let expected = context_exchange(&active.run, 199, 1);
    assert_eq!(
        &active.conversation[active.conversation.len() - expected.len()..],
        expected.as_slice()
    );
    let before = active.conversation.clone();
    assert!(compact_context(&mut active, 256).is_ok());
    assert_eq!(
        active.conversation, before,
        "projection is deterministic and idempotent"
    );
}
#[test]
fn context_projection_enforces_bytes_including_identity_and_reasoning() {
    let mut active = context_run();
    for n in 0..4 {
        active.conversation.push(
            ModelContextItem::assistant_text_with_reasoning(
                format!("text-{n}"),
                "answer",
                Some("r".repeat(100)),
            )
            .expect("reasoning item"),
        );
        active.conversation.extend(context_exchange(
            &active.run,
            n,
            Limits::M0_TEST_TOOL_OUTPUT_BYTES,
        ));
    }
    assert!(conversation_bytes(&active.conversation) > nxa_core::MAX_CONVERSATION_BYTES);
    assert!(compact_context(&mut active, 8192).is_ok());
    assert_eq!(
        active.conversation.len(),
        10,
        "the omission note does not consume a conversation item"
    );
    assert!(!active.context_note.is_empty());
    assert!(
        conversation_bytes(&active.conversation) + active.context_note_bytes
            <= nxa_core::MAX_CONVERSATION_BYTES
    );
    assert!(
        matches!(&active.conversation[1], ModelContextItem::AssistantText { item_key, reasoning: Some(trace), .. } if item_key.as_str() == "text-1" && trace.len() == 100)
    );
}
#[test]
fn context_projection_reserves_instruction_bytes_when_evicting_history() {
    let mut active = context_run();
    for n in 0..4 {
        active.conversation.extend(context_exchange(
            &active.run,
            n,
            Limits::M0_TEST_TOOL_OUTPUT_BYTES - 1024,
        ));
    }
    assert!(conversation_bytes(&active.conversation) < nxa_core::MAX_CONVERSATION_BYTES);
    active.instruction_bytes = nxa_core::MAX_INSTRUCTIONS_BYTES;
    let reduction = compact_context(&mut active, 8192)
        .unwrap_or_else(|_| panic!("context fits after eviction"))
        .expect("instruction pressure evicts an old exchange");
    assert_eq!(
        reduction.retained_bytes,
        conversation_bytes(&active.conversation)
            + active.instruction_bytes
            + active.context_note_bytes
    );
    assert!(reduction.retained_bytes <= nxa_core::MAX_CONVERSATION_BYTES);
    assert_eq!(active.instruction_bytes, nxa_core::MAX_INSTRUCTIONS_BYTES);
}
#[test]
fn archived_context_previews_pinned_outputs_with_a_pending_call() {
    let mut active = context_run();
    for n in 0..53 {
        active
            .conversation
            .extend(uncertain_context_exchange(&active.run, n));
    }
    let pending = uncertain_context_exchange(&active.run, 53).remove(0);
    active.conversation.push(pending.clone());
    let original = active.conversation.clone();
    assert!(compact_context(&mut active, 8192).is_err());
    assert_eq!(active.conversation, original);

    let reduction = compact_context_with_archive(&mut active, 8192, true)
        .unwrap_or_else(|_| panic!("durable output previews should fit"))
        .unwrap();
    assert_eq!(reduction.removed_items, 0);
    assert!(reduction.retained_bytes < nxa_core::MAX_CONVERSATION_BYTES);
    assert_eq!(active.source_cursor, original.len());
    assert_eq!(active.conversation.last(), Some(&pending));
    assert_eq!(
        active.conversation[106], original[106],
        "latest complete result"
    );
    for (before, after) in original.iter().zip(&active.conversation) {
        match (before, after) {
            (
                ModelContextItem::ToolResult {
                    outcome: original, ..
                },
                ModelContextItem::ToolResult { call, outcome, .. },
            ) => {
                assert_eq!(outcome.effect(), EffectState::Unknown);
                assert_eq!(outcome.status(), original.status());
                assert_eq!(outcome.evidence(), original.evidence());
                if outcome.is_truncated() {
                    assert!(
                        outcome
                            .content()
                            .contains(&format!("output_ref={}", call.as_str()))
                    );
                    assert!(
                        outcome
                            .content()
                            .contains("original_output_truncated=false")
                    );
                }
            }
            _ => assert_eq!(before, after),
        }
    }
}
#[test]
fn archived_context_bounds_two_hundred_exchanges_and_restores_original_history() {
    let mut active = context_run();
    active.conversation.clear();
    let mut archive = Vec::new();
    let mut reductions = 0;
    for n in 0..200 {
        active.history_len = active.conversation.len();
        let mut exchange = vec![ModelContextItem::user_text("next task").unwrap()];
        exchange.extend(uncertain_context_exchange(&active.run, n));
        archive.extend(exchange.clone());
        active.conversation.extend(exchange);
        active.source_cursor = active.conversation.len();
        reductions += usize::from(
            compact_context_with_archive(&mut active, 8192, true)
                .unwrap_or_else(|_| panic!("archived exchange {n} should fit"))
                .is_some(),
        );
        assert!(conversation_bytes(&active.conversation) <= nxa_core::MAX_CONVERSATION_BYTES);
    }
    assert!(reductions > 1);
    assert_eq!(active.conversation.len(), 600);
    assert!(conversation_bytes(&archive) > 3 * nxa_core::MAX_CONVERSATION_BYTES);
    let (restored, removed) =
        bounded_restored_history(archive.clone(), 8192, nxa_core::MAX_CONVERSATION_BYTES)
            .expect("same history restores");
    assert_eq!(removed, 0);
    assert_eq!(restored.len(), archive.len());
    assert!(context_calls_are_paired(&restored));
    assert!(conversation_bytes(&restored) < nxa_core::MAX_CONVERSATION_BYTES);
    assert!(
        matches!(&archive[2], ModelContextItem::ToolResult { outcome, .. } if outcome.content().len() == 20_000)
    );
}
#[test]
fn context_projection_keeps_parallel_calls_and_denials_with_their_results() {
    let mut active = context_run();
    let old = context_exchange(&active.run, 0, 1);
    let mut first = context_exchange(&active.run, 1, 1);
    let second = context_exchange(&active.run, 2, 1);
    let denied = CallCandidate::new("denied", "denied-ref", "unknown", "{}").expect("candidate");
    first[0] =
        ModelContextItem::assistant_denied_call(CallId::new("call-1").expect("call"), denied, None)
            .expect("denied item");
    // Use the exact correlation of the denied candidate on its result.
    if let ModelContextItem::ToolResult {
        item_key,
        provider_ref,
        tool,
        outcome,
        ..
    } = &mut first[1]
    {
        *item_key = ItemKey::new("denied").expect("key");
        *provider_ref = nxa_core::ProviderRef::new("denied-ref").expect("ref");
        *tool = ToolId::new("unknown", nxa_core::M0_REVISION).expect("tool");
        *outcome = denied_outcome("unknown tool");
    }
    active.conversation.extend(old);
    active
        .conversation
        .extend([first[0].clone(), second[0].clone(), first[1].clone()]);
    // The newest turn is incomplete: it is never a removable boundary.
    assert!(compact_context(&mut active, 4).is_err());
    active.conversation.push(second[1].clone());
    assert!(compact_context(&mut active, 6).is_ok());
    assert_eq!(
        &active.conversation[1..],
        &[
            first[0].clone(),
            second[0].clone(),
            first[1].clone(),
            second[1].clone()
        ]
    );
    assert!(
        compact_context(&mut active, 4).is_err(),
        "newest complete turn is protected"
    );
}
#[test]
fn context_projection_rejects_opaque_continuation_without_mutation() {
    let mut active = context_run();
    active
        .conversation
        .extend(context_exchange(&active.run, 0, 1));
    active
        .conversation
        .extend(context_exchange(&active.run, 1, 1));
    active.continuation =
        Some(ContinuationData::new("adapter", "profile", vec![1, 2, 3]).expect("continuation"));
    let before = active.conversation.clone();
    let continuation = active.continuation.clone();
    assert!(compact_context(&mut active, 5).is_ok());
    let terminal = compact_context(&mut active, 3).expect_err("explicit limit");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    let error = terminal.error.expect("numeric diagnostic");
    assert_eq!(error.category(), ErrorCategory::ResourceLimit);
    assert!(error.message().contains("max_items=3"));
    assert!(error.message().contains("continuation=1"));
    assert!(!error.message().contains("current task"));
    assert_eq!(active.conversation, before);
    assert_eq!(active.continuation, continuation);
}
#[test]
fn context_projection_never_evicts_unknown_or_uncertain_effects() {
    for (effect, evidence) in [
        (EffectState::Unknown, Evidence::HostObserved),
        (EffectState::KnownApplied, Evidence::Uncertain),
    ] {
        let mut active = context_run();
        let mut uncertain = context_exchange(&active.run, 0, 1);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut uncertain[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                effect,
                evidence,
                "outcome could not establish retry safety",
                false,
            )
            .expect("bounded uncertain outcome");
        } else {
            panic!("exchange ends in its tool result");
        }
        active.conversation.extend(uncertain);
        active
            .conversation
            .extend(context_exchange(&active.run, 1, 1));
        let before = active.conversation.clone();
        let terminal = compact_context(&mut active, 4)
            .expect_err("uncertain oldest exchange cannot be evicted");
        assert_eq!(terminal.outcome, RunOutcome::LimitReached);
        assert_eq!(active.conversation, before);
    }
}
#[test]
fn context_projection_never_evicts_uncertain_inherited_exchanges() {
    let mut active = active_for(&RunId::new("run-context").expect("valid run"));
    let mut history = context_exchange(&active.run, 0, 1);
    if let ModelContextItem::ToolResult { outcome, .. } = &mut history[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            "tool outcome is uncertain",
            false,
        )
        .expect("bounded uncertain outcome");
    }
    active.conversation.extend(history);
    active.history_len = active.conversation.len();
    active
        .conversation
        .push(ModelContextItem::user_text("new task").expect("user"));
    let before = active.conversation.clone();

    let terminal =
        compact_context(&mut active, 2).expect_err("uncertain inherited effects cannot be evicted");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(active.conversation, before);
}
#[test]
fn omission_note_does_not_consume_a_retained_context_item() {
    let mut active = context_run();
    active.history_len = 1;
    active
        .conversation
        .push(ModelContextItem::user_text("new task").expect("user"));
    let before = active.conversation.clone();
    assert!(compact_context(&mut active, 1).is_ok());
    assert_ne!(active.conversation, before);
    assert_eq!(active.conversation.len(), 1);
    assert!(!active.context_note.is_empty());
}
#[test]
fn retained_context_rejects_orphan_results_and_incomplete_calls() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        for (outcome, orphan_result) in [
            (RunOutcome::Completed, false),
            (RunOutcome::Completed, true),
            (RunOutcome::Failed, true),
        ] {
            let (runtime, _streams) = Runtime::new(
                RuntimeConfig {
                    limits: Limits::m0_test(),
                    policy: Policy::m0_test(),
                    has_approval_handler: false,
                },
                Arc::new(NoopProvider),
                Vec::new(),
            );
            let mut active = context_run();
            let run = active.run.clone();
            let mut exchange = context_exchange(&run, 0, 1);
            if outcome == RunOutcome::Failed {
                if let ModelContextItem::ToolResult { outcome, .. } = &mut exchange[1] {
                    *outcome = timeout_outcome("uncertain orphan result");
                }
                let call = CallId::new("call-0").expect("call");
                active.dispatched_calls.insert(call.clone());
                active.outcomes.push(OutcomeSummary {
                    call,
                    status: ExecutionStatus::TimedOut,
                    effect: EffectState::Unknown,
                    evidence: Evidence::Uncertain,
                });
            }
            active
                .conversation
                .push(exchange[usize::from(orphan_result)].clone());
            runtime.shared.state.lock().await.active = Some(active);
            runtime.finish_run(&run, outcome, None).await;
            let state = runtime.shared.state.lock().await;
            assert!(state.history.is_empty(), "malformed context is not cached");
            assert!(state.history_safety_exhausted);
            assert_eq!(state.last.as_ref().expect("finished").outcome, outcome);
        }
    });
}
#[test]
fn context_projection_evicts_inherited_exchanges_before_current_tools() {
    let mut active = context_run();
    active
        .conversation
        .extend(context_exchange(&active.run, 0, 1));
    active.history_len = active.conversation.len();
    active
        .conversation
        .push(ModelContextItem::user_text("new task").expect("user"));
    active
        .conversation
        .extend(context_exchange(&active.run, 1, 1));
    assert!(compact_context(&mut active, 4).is_ok());
    assert_eq!(active.history_len, 0);
    assert_eq!(active.conversation.len(), 3);
    assert!(
        matches!(&active.conversation[0], ModelContextItem::UserText(text) if text.as_str() == "new task")
    );
}
#[test]
fn merge_final_usage_prefers_terminal_counters() {
    let last = Usage::new(Some(10), Some(8), nxa_core::UsageFinality::Final);
    let terminal = Usage::new(Some(3), Some(4), nxa_core::UsageFinality::Final);
    assert_eq!(
        merge_final_usage(Some(last), terminal),
        Usage::new(Some(3), Some(4), nxa_core::UsageFinality::Final)
    );
}
#[test]
fn merge_final_usage_retains_last_final_unknowns() {
    let last = Usage::new(Some(10), Some(8), nxa_core::UsageFinality::Final);
    let terminal = Usage::new(None, None, nxa_core::UsageFinality::Final);
    assert_eq!(
        merge_final_usage(Some(last), terminal),
        Usage::new(Some(10), Some(8), nxa_core::UsageFinality::Final)
    );
}
#[test]
fn merge_final_usage_never_borrows_provisional_counters() {
    let provisional = Usage::new(Some(10), Some(8), nxa_core::UsageFinality::Provisional);
    let terminal = Usage::new(None, None, nxa_core::UsageFinality::Final);
    assert_eq!(
        merge_final_usage(Some(provisional), terminal),
        Usage::new(None, None, nxa_core::UsageFinality::Final),
        "an unknown final counter stays unknown instead of using a provisional value"
    );
    assert_eq!(
        merge_final_usage(None, terminal),
        Usage::new(None, None, nxa_core::UsageFinality::Final),
        "no last usage still yields final unknown counters"
    );
}
#[test]
fn merge_final_usage_merges_each_counter_independently() {
    let last = Usage::new(Some(10), Some(8), nxa_core::UsageFinality::Final);
    let terminal = Usage::new(Some(11), None, nxa_core::UsageFinality::Final);
    assert_eq!(
        merge_final_usage(Some(last), terminal),
        Usage::new(Some(11), Some(8), nxa_core::UsageFinality::Final)
    );
}
#[test]
fn merge_final_usage_relabels_terminal_counters_as_final() {
    let terminal = Usage::new(Some(5), Some(6), nxa_core::UsageFinality::Provisional);
    let merged = merge_final_usage(None, terminal);
    assert_eq!(merged.input_tokens(), Some(5));
    assert_eq!(merged.output_tokens(), Some(6));
    assert_eq!(merged.finality(), nxa_core::UsageFinality::Final);
}
#[test]
fn commit_sequence_advances_on_the_committed_sequence() {
    let run = RunId::new("run-commit").expect("valid run id");
    let mut active = active_for(&run);
    commit_sequence(&mut active, 0);
    assert_eq!(active.next_seq, 1);
    assert_eq!(active.last_seq, Some(0));
    assert!(!active.data_dropped);

    commit_sequence(&mut active, 1);
    assert_eq!(active.next_seq, 2);
    assert_eq!(active.last_seq, Some(1));
    assert!(!active.data_dropped);
}
#[test]
fn commit_sequence_overflow_reports_dropped_without_advancing() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-overflow").expect("valid run id");
    let mut active = active_for(&run);
    active.next_seq = u64::MAX;
    active.last_seq = Some(u64::MAX - 1);
    commit_sequence(&mut active, u64::MAX);
    assert!(active.data_dropped, "overflow is reported, never wrapped");
    assert!(active.sequence_exhausted, "no sequence follows the maximum");
    assert_eq!(active.next_seq, u64::MAX, "exhaustion advances nothing");
    assert_eq!(active.last_seq, Some(u64::MAX));

    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "late"),
    );
    flush_text(&shared, &mut active);
    emit_data(
        &shared,
        &mut active,
        &run,
        EventPayload::ToolCallPreview {
            item_key: "item-1".to_owned(),
        },
    );
    let outcome = emit_control(
        &shared,
        &mut active,
        &run,
        EventPayload::UsageUpdated(Usage::new(None, None, nxa_core::UsageFinality::Final)),
    );
    assert_eq!(
        outcome,
        ControlOutcome::Closed,
        "an exhausted run emits nothing further"
    );
    assert!(active.pending_text.is_none());
    assert_eq!(active.next_seq, u64::MAX, "refused emits reuse no sequence");
    assert_eq!(active.last_seq, Some(u64::MAX));
    assert!(drain(&mut data).is_empty());
}
#[test]
fn buffer_text_keeps_the_first_fragment_pending() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-buffer-first").expect("valid run id");
    let mut active = active_for(&run);
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "hello"),
    );

    let pending = active
        .pending_text
        .as_ref()
        .expect("fragment stays pending");
    assert_eq!(pending.turn.as_str(), "turn-1");
    assert_eq!(pending.item_key, "item-0");
    assert_eq!(pending.text, "hello");
    assert_eq!(active.next_seq, 0);
    assert_eq!(active.last_seq, None);
    assert!(!active.data_dropped);
    assert!(drain(&mut data).is_empty());
}
#[test]
fn buffer_text_coalesces_adjacent_same_turn_item_fragments() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-buffer-merge").expect("valid run id");
    let mut active = active_for(&run);
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "hel"),
    );
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "lo"),
    );
    assert_eq!(active.pending_text.as_ref().expect("pending").text, "hello");
    assert!(drain(&mut data).is_empty(), "coalescing emits nothing yet");

    flush_text(&shared, &mut active);
    let events = drain(&mut data);
    assert_eq!(events.len(), 1);
    assert_delta(&events[0], "turn-1", "item-0", "hello", 0);
    assert!(active.pending_text.is_none());
    assert_eq!(active.next_seq, 1);
    assert_eq!(active.last_seq, Some(0));
}
#[test]
fn buffer_text_emits_the_tail_on_turn_and_item_boundaries() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-buffer-boundary").expect("valid run id");
    let mut active = active_for(&run);
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "a"),
    );
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-2", "item-0", "b"),
    );
    assert_eq!(active.pending_text.as_ref().expect("pending").text, "b");
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-2", "item-1", "c"),
    );
    assert_eq!(active.pending_text.as_ref().expect("pending").text, "c");
    flush_text(&shared, &mut active);

    let events = drain(&mut data);
    assert_eq!(events.len(), 3);
    assert_delta(&events[0], "turn-1", "item-0", "a", 0);
    assert_delta(&events[1], "turn-2", "item-0", "b", 1);
    assert_delta(&events[2], "turn-2", "item-1", "c", 2);
    assert_eq!(active.next_seq, 3);
    assert_eq!(active.last_seq, Some(2));
}
#[test]
fn buffer_text_splits_an_oversized_merge_instead_of_dropping_it() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-buffer-split").expect("valid run id");
    let mut active = active_for(&run);
    let at_bound = "x".repeat(MAX_TEXT_FRAGMENT_BYTES);
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", &at_bound),
    );
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "y"),
    );

    assert_eq!(active.pending_text.as_ref().expect("pending").text, "y");
    let events = drain(&mut data);
    assert_eq!(
        events.len(),
        1,
        "the boundary-sized tail is emitted, not lost"
    );
    assert_delta(&events[0], "turn-1", "item-0", &at_bound, 0);

    flush_text(&shared, &mut active);
    let events = drain(&mut data);
    assert_eq!(events.len(), 1);
    assert_delta(&events[0], "turn-1", "item-0", "y", 1);
}
#[test]
fn flush_text_without_pending_is_a_noop() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-flush-empty").expect("valid run id");
    let mut active = active_for(&run);
    flush_text(&shared, &mut active);
    assert_eq!(active.next_seq, 0);
    assert_eq!(active.last_seq, None);
    assert!(!active.data_dropped);
    assert!(drain(&mut data).is_empty());
}
#[test]
fn emit_data_flushes_pending_text_before_the_payload() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-emit-order").expect("valid run id");
    let mut active = active_for(&run);
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "hello"),
    );
    emit_data(
        &shared,
        &mut active,
        &run,
        EventPayload::ToolCallPreview {
            item_key: "item-1".to_owned(),
        },
    );

    let events = drain(&mut data);
    assert_eq!(events.len(), 2);
    assert_delta(&events[0], "turn-1", "item-0", "hello", 0);
    assert_eq!(events[1].seq(), 1);
    assert!(matches!(
        events[1].payload(),
        EventPayload::ToolCallPreview { item_key } if item_key == "item-1"
    ));
    assert_eq!(active.next_seq, 2);
    assert_eq!(active.last_seq, Some(1));
}
#[test]
fn flush_text_marks_dropped_without_consuming_a_sequence_when_data_is_full() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-data-full").expect("valid run id");
    let session = SessionId::new("sess-data-full").expect("valid session id");
    let mut filler = 0usize;
    loop {
        let filler_event = RunEvent::new(
            session.clone(),
            run.clone(),
            filler as EventSequence,
            EventPayload::ToolCallPreview {
                item_key: "filler".to_owned(),
            },
        );
        if shared.data_tx.try_send(filler_event).is_err() {
            break;
        }
        filler += 1;
    }
    assert_eq!(
        filler, DATA_CAPACITY,
        "filler saturates the bounded data channel"
    );

    let mut active = active_for(&run);
    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "lost"),
    );
    flush_text(&shared, &mut active);
    assert!(
        active.pending_text.is_none(),
        "a dropped fragment is not retained"
    );
    assert!(active.data_dropped);
    assert_eq!(
        active.next_seq, 0,
        "dropped presentation traffic consumes no sequence"
    );
    assert_eq!(active.last_seq, None);

    emit_data(
        &shared,
        &mut active,
        &run,
        EventPayload::ToolCallPreview {
            item_key: "also-lost".to_owned(),
        },
    );
    assert!(active.data_dropped);
    assert_eq!(active.next_seq, 0);

    let events = drain(&mut data);
    assert_eq!(events.len(), DATA_CAPACITY);
    assert!(
        events
            .iter()
            .all(|event| matches!(event.payload(), EventPayload::ToolCallPreview { .. })),
        "the dropped fragment never reached the channel"
    );
}
