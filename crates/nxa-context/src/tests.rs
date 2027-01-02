use super::*;
use nxa_core::{
    CallId, M0_REVISION, ModelInstructions, NormalizedArgs, RunId, ToolCall, ToolId, ToolOutcome,
    ToolSpec, TurnId,
};

fn request() -> ModelRequest {
    ModelRequest::new(
        RunId::new("run").unwrap(),
        TurnId::new("turn").unwrap(),
        "model",
        vec![],
        None,
        1024,
    )
    .unwrap()
}

fn exchange(id: &str, effect: EffectState) -> Vec<ModelContextItem> {
    exchange_with("host_read", "{}", id, effect)
}

fn exchange_with(
    tool_name: &str,
    args: &str,
    id: &str,
    effect: EffectState,
) -> Vec<ModelContextItem> {
    let call = ToolCall::new(
        RunId::new("run").unwrap(),
        TurnId::new("turn").unwrap(),
        CallId::new(id).unwrap(),
        ToolId::new(tool_name, M0_REVISION).unwrap(),
        NormalizedArgs::new(args).unwrap(),
    );
    vec![
        ModelContextItem::assistant_call(id, id, call.clone()).unwrap(),
        ModelContextItem::tool_result(
            call.call().clone(),
            id,
            id,
            call.tool().clone(),
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                effect,
                Evidence::HostObserved,
                "source",
                false,
            )
            .unwrap(),
        )
        .unwrap(),
    ]
}

#[test]
fn repeated_action_signal_requires_three_identical_resolved_actions_and_results() {
    let mut items = vec![ModelContextItem::user_text("inspect the implementation").unwrap()];
    for id in ["one", "two"] {
        items.extend(exchange(id, EffectState::KnownNotApplied));
    }
    assert_eq!(repeated_action_run(&items), None);

    let mut changed = vec![ModelContextItem::user_text("task").unwrap()];
    changed.extend(exchange("one", EffectState::KnownNotApplied));
    changed.extend(exchange_with(
        "host_search",
        "{}",
        "two",
        EffectState::KnownNotApplied,
    ));
    changed.extend(exchange_with(
        "host_search",
        r#"{"path":"src"}"#,
        "three",
        EffectState::KnownNotApplied,
    ));
    assert_eq!(repeated_action_run(&changed), None);
    items.extend(exchange("three", EffectState::KnownNotApplied));
    assert_eq!(repeated_action_run(&items), Some(3));

    if let ModelContextItem::ToolResult { outcome, .. } = items.last_mut().unwrap() {
        *outcome = ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownNotApplied,
            Evidence::HostObserved,
            "different result",
            false,
        )
        .unwrap();
    }
    assert_eq!(repeated_action_run(&items), None);

    if let ModelContextItem::ToolResult { outcome, .. } = items.last_mut().unwrap() {
        *outcome = ToolOutcome::new(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            "unknown result",
            false,
        )
        .unwrap();
    }
    assert_eq!(repeated_action_run(&items), None);
}

#[test]
fn repeated_action_signal_respects_corrections_pairs_and_bounded_window() {
    let mut corrected = vec![ModelContextItem::user_text("original task").unwrap()];
    corrected.extend(exchange("one", EffectState::KnownNotApplied));
    corrected.extend(exchange("two", EffectState::KnownNotApplied));
    corrected.push(ModelContextItem::user_text("Correction: inspect a different file").unwrap());
    corrected.extend(exchange("three", EffectState::KnownNotApplied));
    corrected.extend(exchange("four", EffectState::KnownNotApplied));
    assert_eq!(repeated_action_run(&corrected), None);

    let mut malformed = vec![ModelContextItem::user_text("task").unwrap()];
    malformed.extend(exchange("one", EffectState::KnownNotApplied));
    malformed.push(
        ModelContextItem::tool_result(
            CallId::new("orphan").unwrap(),
            "orphan",
            "orphan",
            ToolId::new("host_read", M0_REVISION).unwrap(),
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownNotApplied,
                Evidence::HostObserved,
                "source",
                false,
            )
            .unwrap(),
        )
        .unwrap(),
    );
    malformed.extend(exchange("two", EffectState::KnownNotApplied));
    malformed.extend(exchange("three", EffectState::KnownNotApplied));
    assert_eq!(repeated_action_run(&malformed), None);

    let mut bounded = vec![ModelContextItem::user_text("task").unwrap()];
    for id in ["one", "two", "three"] {
        bounded.extend(exchange(id, EffectState::KnownNotApplied));
    }
    // Five later actions leave the repeated run within the eight-action
    // window, while nine later actions evict it.
    for index in 0..5 {
        let mut action = exchange(&format!("tail-{index}"), EffectState::KnownApplied);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut action[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                format!("different-{index}"),
                false,
            )
            .unwrap();
        }
        bounded.extend(action);
    }
    assert_eq!(repeated_action_run(&bounded), Some(3));
    for index in 5..9 {
        let mut action = exchange(&format!("tail-{index}"), EffectState::KnownApplied);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut action[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                format!("different-{index}"),
                false,
            )
            .unwrap();
        }
        bounded.extend(action);
    }
    assert_eq!(repeated_action_run(&bounded), None);

    let mut denied = vec![ModelContextItem::user_text("task").unwrap()];
    for id in ["one", "two", "three"] {
        denied.extend(exchange(id, EffectState::NotStarted));
    }
    let mut denied_action = exchange("four", EffectState::NotStarted);
    if let ModelContextItem::ToolResult { outcome, .. } = &mut denied_action[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::Denied,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "source",
            false,
        )
        .unwrap();
    }
    denied.extend(denied_action);
    denied.extend(exchange("five", EffectState::NotStarted));
    assert_eq!(repeated_action_run(&denied), None);

    let mut trailing_call = vec![ModelContextItem::user_text("task").unwrap()];
    for id in ["one", "two", "three"] {
        trailing_call.extend(exchange(id, EffectState::KnownNotApplied));
    }
    if let ModelContextItem::AssistantCall { call, .. } =
        &exchange("unfinished", EffectState::KnownNotApplied)[0]
    {
        trailing_call.push(
            ModelContextItem::assistant_call("unfinished", "unfinished", call.clone()).unwrap(),
        );
    }
    assert_eq!(repeated_action_run(&trailing_call), None);
}

#[test]
fn repeated_action_signal_does_not_pair_a_late_result_after_a_mismatch() {
    let mut items = exchange("first", EffectState::KnownNotApplied);
    let mut pending = exchange("second", EffectState::KnownNotApplied);
    let late_result = pending.pop().unwrap();
    items.extend(pending);
    let mut wrong = exchange("wrong", EffectState::KnownNotApplied);
    items.push(wrong.pop().unwrap());
    items.push(late_result);
    items.extend(exchange("third", EffectState::KnownNotApplied));
    items.extend(exchange("fourth", EffectState::KnownNotApplied));
    assert_eq!(repeated_action_run(&items), None);
}

#[test]
fn estimate_includes_all_payloads_but_not_generation_budget() {
    let base = request();
    let instructions = base
        .clone()
        .with_instructions(ModelInstructions::new("agent".repeat(30), "environment").unwrap())
        .unwrap();
    let noted = instructions
        .clone()
        .with_context_note("runtime note".repeat(30))
        .unwrap();
    let mut items = vec![
        ModelContextItem::user_text("中文任务和代码 fn main() {}".repeat(20)).unwrap(),
        ModelContextItem::assistant_text_with_reasoning(
            "answer",
            "working",
            Some("reasoning".repeat(30)),
        )
        .unwrap(),
    ];
    items.extend(exchange("call", EffectState::KnownNotApplied));
    let conversation = noted.clone().with_conversation(items).unwrap();
    let tools = conversation
        .clone()
        .with_tool_definitions(vec![
            ToolSpec::new(
                ToolId::new("host_read", M0_REVISION).unwrap(),
                "read files".repeat(30),
                r#"{"type":"object","properties":{"path":{"type":"string"}}}"#,
            )
            .unwrap(),
        ])
        .unwrap();
    assert!(estimated_input_tokens(&instructions) > estimated_input_tokens(&base));
    assert!(estimated_input_tokens(&noted) > estimated_input_tokens(&instructions));
    assert!(estimated_input_tokens(&conversation) > estimated_input_tokens(&noted));
    assert!(estimated_input_tokens(&tools) > estimated_input_tokens(&conversation));
    assert_eq!(
        estimated_input_tokens(&tools.clone().with_max_output_tokens(100).unwrap()),
        estimated_input_tokens(&tools)
    );
    let tool_bytes = tools
        .tool_definitions()
        .iter()
        .map(|tool| {
            tool.id().name().len() + tool.description().len() + tool.input_schema_json().len()
        })
        .sum::<usize>();
    assert_eq!(
        estimated_input_tokens(&tools),
        estimated_input_tokens_for(
            tools.instructions().payload_bytes(),
            tools.context_note_bytes(),
            tools.conversation(),
            tool_bytes,
            tools.tool_definitions().len(),
        )
    );
    let mut estimator = TokenEstimator::default();
    assert_eq!(
        estimator.estimate(&tools),
        estimator.estimate_from_raw(estimated_input_tokens(&tools))
    );
    estimator.observe(
        estimated_input_tokens(&tools),
        Some(estimated_input_tokens(&tools) * 2),
    );
    assert_eq!(
        estimator.estimate(&tools),
        estimator.estimate_from_raw(estimated_input_tokens(&tools))
    );
}

#[test]
fn calibration_raises_immediately_and_lowers_only_after_a_full_observation_window() {
    let request = request();
    let mut estimator = TokenEstimator::default();
    let baseline = estimator.estimate(&request);
    let raw = estimator.raw_estimate(&request);
    estimator.observe(raw, Some(raw * 3));
    let calibrated = estimator.estimate(&request);
    assert!(calibrated >= baseline * 3);
    for _ in 0..14 {
        estimator.observe(raw, Some(raw));
        assert_eq!(estimator.estimate(&request), calibrated);
    }
    estimator.observe(raw, Some(raw));
    assert_eq!(estimator.scale_millis(), 1200);
    assert!(estimator.estimate(&request) < calibrated);
    for observed in [None, Some(0)] {
        estimator.observe(raw, observed);
    }
    estimator.observe(0, Some(u64::MAX));
    assert_eq!(estimator.scale_millis(), 1200);
}

#[test]
fn calibration_does_not_drop_below_unscaled_estimate_and_tracks_recent_observations() {
    let request = request();
    let mut estimator = TokenEstimator::default();
    let raw = estimator.raw_estimate(&request);
    for _ in 0..16 {
        estimator.observe(raw, Some(raw / 2));
    }
    assert_eq!(estimator.scale_millis(), 1000);
    let initial = estimator.estimate(&request);
    for _ in 0..16 {
        estimator.observe(raw, Some(raw * 2));
    }
    assert_eq!(estimator.scale_millis(), 2400);
    assert!(estimator.estimate(&request) > initial);
}

#[test]
fn memory_projection_preserves_source_and_explicitly_labels_derived_text() {
    let items = vec![ModelContextItem::user_text("task").unwrap()];
    let projected = conversation_with_memory(&items, Some("derived facts")).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(projected.len(), 3);
    assert_eq!(projected.last(), items.first());
    assert!(
        matches!(&projected[1], ModelContextItem::AssistantText { text, .. } if text.as_str().starts_with(MEMORY_LABEL))
    );
    assert_eq!(memory_bytes(None), 0);
    assert!(memory_bytes(Some("derived facts")) > "derived facts".len());
}

#[test]
fn retained_evidence_is_never_an_assistant_prefill_for_a_new_task() {
    let prompt = ModelContextItem::user_text("save the results").unwrap();
    let mut items = vec![prompt.clone()];
    for n in 0..83 {
        items.push(
            ModelContextItem::assistant_text(EVIDENCE_KEY, format!("{EVIDENCE_LABEL}{n}")).unwrap(),
        );
    }
    for memory in [None, Some("previous task")] {
        let request = conversation_with_memory(&items, memory).unwrap();
        assert!(request[0].starts_exchange());
        assert_eq!(request.last(), Some(&prompt));
        assert_eq!(&request[request.len() - 84..request.len() - 1], &items[1..]);
    }
    items.extend(exchange("live", EffectState::Unknown));
    assert_eq!(conversation_with_memory(&items, None).unwrap(), items);
}

#[test]
fn summaries_require_complete_bounded_text_and_matching_stream_prefixes() {
    use nxa_core::{CallCandidate, TurnFinished, Usage, UsageFinality};
    let stop = |reason| {
        ProviderEvent::TurnFinished(TurnFinished::new(
            reason,
            Usage::new(None, None, UsageFinality::Final),
            None,
        ))
    };
    let text = |value: &str| ProviderEvent::TextDelta {
        item_key: "summary".to_owned(),
        text: value.to_owned(),
    };
    let events = vec![text("derived "), text("memory"), stop(FinishReason::Stop)];
    let mut prefixes = HashMap::from([("summary".to_owned(), "derived".to_owned())]);
    assert_eq!(
        summary_text(&events, &prefixes).as_deref(),
        Some("derived memory")
    );
    prefixes.insert("summary".to_owned(), "different".to_owned());
    assert!(summary_text(&events, &prefixes).is_none());
    for events in [
        vec![text("partial"), stop(FinishReason::OutputLimit)],
        vec![text(" \n"), stop(FinishReason::Stop)],
        vec![
            text(&"x".repeat(MAX_MEMORY_BYTES + 1)),
            stop(FinishReason::Stop),
        ],
        vec![
            ProviderEvent::ToolCallReady(
                CallCandidate::new("call", "ref", "host_read", "{}").unwrap(),
            ),
            text("memory"),
            stop(FinishReason::Stop),
        ],
    ] {
        assert!(summary_text(&events, &HashMap::new()).is_none());
    }
    assert!(
        summary_text(
            &[
                text(&"x".repeat(MAX_MEMORY_BYTES)),
                stop(FinishReason::Stop)
            ],
            &HashMap::new()
        )
        .is_some()
    );
}

#[test]
fn summary_reduction_retains_uncertain_evidence_and_full_originals() {
    let mut items = vec![ModelContextItem::user_text("old task").unwrap()];
    let mut old = exchange("uncertain", EffectState::Unknown);
    if let ModelContextItem::AssistantCall { reasoning, .. } = &mut old[0] {
        *reasoning = Some("verbose private reasoning".repeat(100));
    }
    if let ModelContextItem::ToolResult { outcome, .. } = &mut old[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            format!("HEAD{}TAIL", "中".repeat(2000)),
            true,
        )
        .unwrap();
    }
    items.extend(old);
    items.push(ModelContextItem::user_text("current task").unwrap());
    for id in ["recent1", "recent2", "recent3"] {
        items.extend(exchange(id, EffectState::KnownNotApplied));
    }
    let original = items.clone();
    let mut saw_evidence = false;
    let plan = plan_summary_reduction(&items, 3, 0, |candidate| {
        if candidate.iter().any(is_retained_evidence) {
            saw_evidence = true;
            assert_eq!(candidate.len(), 8);
        }
        Ok::<_, ()>(
            candidate
                .iter()
                .map(|item| item.payload_bytes() as u64)
                .sum(),
        )
    })
    .unwrap();
    assert!(saw_evidence);
    assert_eq!(items, original);
    assert_eq!(plan.removed, original[..3]);
    assert_eq!(plan.history_len, 0);
    assert_eq!(plan.items[0], original[3]);
    assert_eq!(plan.items[2..], original[4..]);
    let ModelContextItem::AssistantText {
        text, reasoning, ..
    } = &plan.items[1]
    else {
        panic!("expected retained evidence");
    };
    assert!(reasoning.is_none());
    for expected in [
        "run=\"run\"",
        "turn=\"turn\"",
        "call=\"uncertain\"",
        "host_read",
        "normalized_arguments=\"{}\"",
        "provider_ref=\"uncertain\"",
        "status=TimedOut",
        "effect=Unknown",
        "evidence=Uncertain",
        "original_output_truncated=true",
        "preview_omitted=true",
        "HEAD",
        "TAIL",
        "middle of archived output omitted",
        "do not blindly retry",
    ] {
        assert!(text.as_str().contains(expected), "missing {expected}");
    }
    assert!(!text.as_str().contains("verbose private reasoning"));
    assert!(text.as_str().len() < 2000);
    assert!(context_calls_are_paired(&plan.items));
}

#[test]
fn evidence_output_preview_is_bounded_utf8_safe_and_keeps_both_ends() {
    let source = format!("HEAD{}TAIL", "中".repeat(100));
    let (preview, omitted) = evidence_output_preview(&source, 16);
    assert!(omitted);
    assert!(preview.starts_with("HEAD中"));
    assert!(preview.ends_with("中TAIL"));
    assert!(preview.len() <= 16 + "[middle of archived output omitted]".len());
    let (whole, omitted) = evidence_output_preview("短", 16);
    assert!(!omitted);
    assert_eq!(whole, "短");
}

#[test]
fn summary_evidence_is_stable_across_reductions_and_legacy_eviction() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    for id in ["old", "one", "two", "three"] {
        items.extend(exchange(id, EffectState::Unknown));
    }
    let first =
        plan_summary_reduction(&items, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    let evidence = first
        .items
        .iter()
        .find(|item| is_retained_evidence(item))
        .unwrap()
        .clone();
    assert!(!history_exchange_effects_certain(std::slice::from_ref(
        &evidence
    )));
    let mut next = first.items.clone();
    next.extend(exchange("four", EffectState::KnownNotApplied));
    let second =
        plan_summary_reduction(&next, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert!(second.items.contains(&evidence));
    assert!(!second.removed.iter().any(is_retained_evidence));
    assert_eq!(
        second
            .items
            .iter()
            .filter(|item| is_retained_evidence(item))
            .count(),
        2
    );

    // Place the projection before a certain group: legacy current-task
    // selection must not reset its pin when it encounters that call.
    let mut legacy = vec![
        ModelContextItem::user_text("task").unwrap(),
        evidence.clone(),
    ];
    legacy.extend(exchange("safe", EffectState::KnownNotApplied));
    legacy.extend(exchange("latest", EffectState::KnownNotApplied));
    assert!(oldest_removable_exchange(&legacy).is_none());
    let truncation =
        plan_reduction(&legacy, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert_eq!(truncation.items, legacy);
    assert!(
        project_bounded_history(
            &legacy,
            0,
            ContextBounds {
                max_items: 1,
                max_bytes: usize::MAX,
                reserved_items: 0,
                reserved_bytes: 0,
            }
        )
        .is_none()
    );
    legacy.push(ModelContextItem::user_text("next task").unwrap());
    assert!(removable_exchange(&legacy, legacy.len() - 1).is_none());
    assert_eq!(
        project_tool_outputs(&legacy, 1, false).unwrap()[1],
        evidence
    );
}

#[test]
fn summary_keeps_three_complete_groups_across_boundary_including_parallel_calls() {
    let mut items = vec![ModelContextItem::user_text("old task").unwrap()];
    items.extend(exchange("old", EffectState::KnownNotApplied));
    items.extend(exchange("recent1", EffectState::Unknown));
    let first = exchange("parallel1", EffectState::Unknown);
    let second = exchange("parallel2", EffectState::KnownNotApplied);
    items.extend([
        first[0].clone(),
        second[0].clone(),
        second[1].clone(),
        first[1].clone(),
    ]);
    let history_len = items.len();
    items.push(ModelContextItem::user_text("current task").unwrap());
    items.extend(exchange("recent3", EffectState::KnownNotApplied));
    let plan = plan_summary_reduction(&items, history_len, 0, |items| {
        Ok::<_, ()>(items.len() as u64)
    })
    .unwrap();
    assert_eq!(plan.removed, items[1..3]);
    assert_eq!(plan.history_len, history_len - 2);
    assert_eq!(plan.items[1..], items[3..]);
    assert!(context_calls_are_paired(&plan.items));
}

#[test]
fn summary_keeps_all_groups_when_only_three_fit_and_pins_uncertain_statuses() {
    for (status, effect, evidence) in [
        (
            ExecutionStatus::Cancelled,
            EffectState::KnownNotApplied,
            Evidence::HostObserved,
        ),
        (
            ExecutionStatus::Interrupted,
            EffectState::KnownApplied,
            Evidence::HostObserved,
        ),
        (
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::Uncertain,
        ),
    ] {
        let mut items = vec![ModelContextItem::user_text("task").unwrap()];
        for id in ["one", "two", "three"] {
            items.extend(exchange(id, EffectState::KnownNotApplied));
        }
        let unchanged =
            plan_summary_reduction(&items, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
        assert!(unchanged.removed.is_empty());
        assert_eq!(unchanged.items, items);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut items[2] {
            *outcome =
                ToolOutcome::new(status, effect, evidence, "observed output", false).unwrap();
        }
        items.extend(exchange("four", EffectState::KnownNotApplied));
        let plan =
            plan_summary_reduction(&items, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
        assert_eq!(plan.removed, items[1..3]);
        assert!(plan.items.iter().any(is_retained_evidence));
        assert!(context_calls_are_paired(&plan.items));
    }
}

#[test]
fn summary_malformed_pending_and_invalid_boundaries_fail_closed() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    for id in ["old", "one", "two", "three"] {
        items.extend(exchange(id, EffectState::Unknown));
    }
    let mut pending = items.clone();
    pending.push(exchange("pending", EffectState::Unknown).remove(0));
    let mut duplicate = items.clone();
    duplicate.extend(exchange("old", EffectState::Unknown));
    let mut orphan = items.clone();
    orphan.push(exchange("orphan", EffectState::Unknown).remove(1));
    for (source, boundary) in [
        (&pending, 0),
        (&duplicate, 0),
        (&orphan, 0),
        (&items, 1),
        (&items, usize::MAX),
    ] {
        let plan =
            plan_summary_reduction(source, boundary, 0, |items| Ok::<_, ()>(items.len() as u64))
                .unwrap();
        assert!(plan.removed.is_empty());
        assert_eq!(&plan.items, source);
    }
    let original = items.clone();
    let mut estimates = 0;
    let result = plan_summary_reduction(&items, 0, 0, |_| {
        estimates += 1;
        if estimates == 1 {
            Ok(100)
        } else {
            Err("estimate failed")
        }
    });
    assert!(result.is_err());
    assert_eq!(items, original);
}

#[test]
fn planning_is_transactional_and_keeps_current_task_and_latest_exchange() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    items.extend(exchange("first", EffectState::KnownNotApplied));
    items.extend(exchange("latest", EffectState::KnownNotApplied));
    let plan = plan_reduction(&items, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(plan.removed.len(), 2);
    assert_eq!(plan.items.len(), 3);
    assert_eq!(plan.items[0], items[0]);
    assert!(context_calls_are_paired(&plan.items));
    let failed = plan_reduction(&items, 0, 0, |_| Err::<u64, _>("cannot estimate"));
    assert!(failed.is_err());
    assert_eq!(items.len(), 5);
}

#[test]
fn uncertain_or_unpaired_history_is_not_removable() {
    let mut uncertain = vec![ModelContextItem::user_text("old task").unwrap()];
    uncertain.extend(exchange("unknown", EffectState::Unknown));
    uncertain.push(ModelContextItem::user_text("current task").unwrap());
    assert!(removable_exchange(&uncertain, 3).is_none());
    assert!(removable_exchange(&uncertain, 100).is_none());
    let mut unmatched = vec![ModelContextItem::user_text("old task").unwrap()];
    unmatched.push(exchange("pending", EffectState::KnownNotApplied).remove(0));
    unmatched.push(ModelContextItem::user_text("current task").unwrap());
    assert!(removable_exchange(&unmatched, 2).is_none());
}

#[test]
fn output_projection_preserves_uncertainty_and_original_records() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    items.extend(exchange("uncertain", EffectState::Unknown));
    if let ModelContextItem::ToolResult { outcome, .. } = &mut items[2] {
        *outcome = nxa_core::ToolOutcome::new(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            "中文".repeat(4000),
            false,
        )
        .unwrap();
    }
    items.extend(exchange("latest", EffectState::KnownNotApplied));
    let original = items.clone();
    let projected = project_old_tool_outputs(&items, 2048).unwrap();
    assert_eq!(items, original);
    assert_eq!(projected[1], items[1]);
    assert_eq!(&projected[3..], &items[3..]);
    let ModelContextItem::ToolResult { outcome, .. } = &projected[2] else {
        panic!("expected tool result");
    };
    assert_eq!(outcome.status(), ExecutionStatus::TimedOut);
    assert_eq!(outcome.effect(), EffectState::Unknown);
    assert_eq!(outcome.evidence(), Evidence::Uncertain);
    assert!(outcome.is_truncated());
    assert!(outcome.content().contains("not a complete result"));
    assert!(
        outcome
            .content()
            .contains("status=TimedOut effect=Unknown evidence=Uncertain")
    );
    assert!(outcome.content().len() < 2500);
    assert!(context_calls_are_paired(&projected));
    let mut pending = items.clone();
    pending.push(exchange("pending", EffectState::KnownNotApplied).remove(0));
    assert_eq!(project_old_tool_outputs(&pending, 2048).unwrap(), pending);
}

#[test]
fn emergency_projection_shortens_pinned_outputs_and_keeps_pending_calls() {
    let pinned = |id: &str, bytes: usize| {
        let mut items = exchange_with("host_exec", "{}", id, EffectState::Unknown);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut items[1] {
            *outcome = nxa_core::ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::Unknown,
                Evidence::HostObserved,
                "x".repeat(bytes),
                false,
            )
            .unwrap();
        }
        items
    };
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    items.extend(pinned("first", 9000));
    items.extend(pinned("latest", 9000));
    let pending = pinned("pending", 1).remove(0);
    items.push(pending.clone());
    let original = items.clone();
    // A pending call makes normal pairing checks reject the transcript;
    // the emergency path keeps that group intact instead of rewriting it.
    assert!(!context_calls_are_paired(&items));
    assert_eq!(project_old_tool_outputs(&items, 512).unwrap(), items);

    let preserved = project_archived_outputs(&items, true).unwrap();
    assert_eq!(preserved.len(), items.len());
    assert_eq!(preserved.last(), Some(&pending));
    assert!(
        matches!(&preserved[2], ModelContextItem::ToolResult { outcome, .. }
        if outcome.is_truncated() && outcome.content().len() < 1000)
    );
    assert!(
        matches!(&preserved[4], ModelContextItem::ToolResult { outcome, .. }
        if !outcome.is_truncated() && outcome.content().len() == 9000)
    );

    let shortened = project_archived_outputs(&items, false).unwrap();
    assert!(
        matches!(&shortened[4], ModelContextItem::ToolResult { outcome, .. }
        if outcome.is_truncated() && outcome.content().len() < 1000)
    );
    for index in [2, 4] {
        let ModelContextItem::ToolResult { call, outcome, .. } = &shortened[index] else {
            panic!("expected tool result");
        };
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::HostObserved);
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
    assert_eq!(items, original, "source records stay unchanged");
}

#[test]
fn request_projection_bounds_command_output_from_its_first_exposure() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    let mut command = exchange_with(
        "host_exec",
        r#"{"argv":["test"]}"#,
        "command",
        EffectState::KnownNotApplied,
    );
    let mut content = String::from("starting test\n");
    for _ in 0..500 {
        content.push_str("warning: deprecated API\n");
    }
    content.push_str("failure: assertion failed\ntest result: FAILED\n");
    content.push_str(&"x".repeat(8192));
    if let ModelContextItem::ToolResult { outcome, .. } = &mut command[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::Failed,
            EffectState::KnownNotApplied,
            Evidence::HostObserved,
            content,
            false,
        )
        .unwrap();
    }
    items.extend(command.clone());
    items.extend(exchange("latest-read", EffectState::KnownNotApplied));
    let original = items.clone();
    let projected =
        project_tool_outputs_for_request(&items, 2048, 4096, true).expect("projection builds");
    assert_eq!(items, original);
    let ModelContextItem::ToolResult { outcome, .. } = &projected[2] else {
        panic!("command result");
    };
    assert!(outcome.is_truncated());
    assert!(outcome.content().contains("output_ref=command"));
    assert!(outcome.content().contains("failure: assertion failed"));
    assert!(outcome.content().contains("[repeated "));
    assert!(outcome.content().contains(" times]"));
    assert!(outcome.content().len() < 6500);
    assert_eq!(&projected[3..], &items[3..]);

    let mut later = original.clone();
    later.extend(exchange("later", EffectState::KnownNotApplied));
    let later_projected =
        project_tool_outputs_for_request(&later, 2048, 4096, true).expect("projection builds");
    assert_eq!(
        later_projected[2], projected[2],
        "command projection is stable across later turns"
    );

    let mut without_archive = vec![ModelContextItem::user_text("task").unwrap()];
    without_archive.extend(command);
    assert_eq!(
        project_tool_outputs_for_request(&without_archive, 2048, 4096, false)
            .expect("projection builds"),
        without_archive,
        "command output stays full when archive retrieval is unavailable"
    );
    let latest_command = project_tool_outputs_for_request(&without_archive, 2048, 4096, true)
        .expect("projection builds");
    assert!(matches!(
        &latest_command[2],
        ModelContextItem::ToolResult { outcome, .. } if outcome.is_truncated()
    ));
}

#[test]
fn request_projection_leaves_complete_non_command_output_stable() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    for (tool, id) in [("host_read", "old-read"), ("host_search", "old-search")] {
        let mut group = exchange_with(tool, "{}", id, EffectState::KnownNotApplied);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut group[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownNotApplied,
                Evidence::HostObserved,
                "result line\n".repeat(1024),
                false,
            )
            .unwrap();
        }
        items.extend(group);
    }
    items.extend(exchange("latest", EffectState::KnownNotApplied));
    let original = items.clone();
    assert_eq!(
        project_tool_outputs_for_request(&items, 2048, 4096, true).expect("projection builds"),
        original,
        "non-command captures must not change when a newer group arrives"
    );
    assert_eq!(items, original);
}

#[test]
fn precompaction_pruning_bounds_old_results_and_large_certain_arguments() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    let large_args = format!(
        r#"{{"path":"src/lib.rs","content":"{}"}}"#,
        "a".repeat(20_000)
    );
    let mut write = exchange_with(
        "host_write",
        &large_args,
        "write-one",
        EffectState::KnownApplied,
    );
    if let ModelContextItem::ToolResult { outcome, .. } = &mut write[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            "wrote src/lib.rs",
            false,
        )
        .unwrap();
    }
    items.extend(write);
    let mut old = exchange_with(
        "host_exec",
        r#"{"argv":["test"]}"#,
        "cmd",
        EffectState::Unknown,
    );
    if let ModelContextItem::ToolResult { outcome, .. } = &mut old[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::Failed,
            EffectState::Unknown,
            Evidence::Uncertain,
            format!("HEAD{}TAIL", "m".repeat(20_000)),
            false,
        )
        .unwrap();
    }
    items.extend(old);
    items.extend(exchange("latest", EffectState::KnownNotApplied));
    let original = items.clone();

    let mut archived = prune_context_payloads(&items, true).unwrap();
    assert_eq!(items, original, "source conversation is untouched");
    assert_eq!(archived.len(), original.len());
    assert!(context_calls_are_paired(&archived));
    let ModelContextItem::AssistantCall { call, .. } = &archived[1] else {
        panic!("expected pruned call");
    };
    assert_eq!(call.call().as_str(), "write-one");
    assert_eq!(call.tool().name(), "host_write");
    let args: serde_json::Value = serde_json::from_str(call.args().as_str()).unwrap();
    let record = &args[PRUNED_ARGUMENTS_KEY];
    assert_eq!(record["path"], "src/lib.rs");
    assert_eq!(record["original_arguments_bytes"], large_args.len());
    assert_eq!(record["content_bytes"], 20_000);
    assert!(
        record["content_digest"]
            .as_str()
            .unwrap()
            .starts_with("fnv1a64:")
    );
    assert!(
        record["arguments_digest"]
            .as_str()
            .unwrap()
            .starts_with("fnv1a64:")
    );
    assert_eq!(record["outcome"]["status"], "Succeeded");
    assert_eq!(record["outcome"]["effect"], "KnownApplied");
    assert!(call.args().as_str().len() < 2048);
    let ModelContextItem::ToolResult { outcome, .. } = &archived[4] else {
        panic!("expected pruned result");
    };
    assert_eq!(outcome.status(), ExecutionStatus::Failed);
    assert_eq!(outcome.effect(), EffectState::Unknown);
    assert_eq!(outcome.evidence(), Evidence::Uncertain);
    assert!(outcome.is_truncated());
    let content = outcome.content();
    assert!(content.starts_with("HEAD"));
    assert!(content.ends_with("TAIL"));
    assert!(content.contains("middle of tool output omitted"));
    assert!(content.contains("output_ref=cmd"));
    assert!(content.contains("status=Failed effect=Unknown evidence=Uncertain"));
    assert!(content.contains("original_output_truncated=false"));
    assert!(content.contains("host_archive"));
    assert!(content.len() < 6_500);
    assert_eq!(
        &archived[5..],
        &original[5..],
        "newest group stays verbatim"
    );

    // Without archive retrieval the old result is still bounded, while the
    // marker tells the model why retrieval is unavailable.
    archived = prune_context_payloads(&items, false).unwrap();
    let ModelContextItem::ToolResult { outcome, .. } = &archived[4] else {
        panic!("expected pruned result");
    };
    assert!(
        outcome
            .content()
            .contains("Archive retrieval is unavailable")
    );
}

#[test]
fn precompaction_pruning_preserves_uncertain_arguments_and_latest_results() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    let large_args = format!(r#"{{"path":"src/a","content":"{}"}}"#, "z".repeat(12_000));
    let mut uncertain = exchange_with("host_write", &large_args, "uncertain", EffectState::Unknown);
    if let ModelContextItem::ToolResult { outcome, .. } = &mut uncertain[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::Unknown,
            Evidence::HostObserved,
            "unknown effect",
            false,
        )
        .unwrap();
    }
    items.extend(uncertain);
    let large_args_latest = format!(r#"{{"path":"src/b","content":"{}"}}"#, "q".repeat(12_000));
    let mut latest = exchange_with(
        "host_write",
        &large_args_latest,
        "latest",
        EffectState::KnownApplied,
    );
    if let ModelContextItem::ToolResult { outcome, .. } = &mut latest[1] {
        *outcome = ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            "r".repeat(10_000),
            false,
        )
        .unwrap();
    }
    items.extend(latest);
    let original = items.clone();
    let projected = prune_context_payloads(&items, true).unwrap();
    assert_eq!(projected[1], original[1], "uncertain arguments stay exact");
    assert!(matches!(
        &projected[3],
        ModelContextItem::AssistantCall { call, .. }
            if call.args().as_str().contains(PRUNED_ARGUMENTS_KEY)
    ));
    assert!(matches!(
        &projected[4],
        ModelContextItem::ToolResult { outcome, .. }
            if outcome.content().len() == 10_000 && !outcome.is_truncated()
    ));
    assert_eq!(items, original);
}

#[test]
fn reasoning_replay_projection_is_provider_aware_and_preserves_pairs() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    for (id, reasoning) in [("one", "old trace one"), ("two", "old trace two")] {
        let mut group = exchange(id, EffectState::KnownNotApplied);
        if let ModelContextItem::AssistantCall {
            reasoning: trace, ..
        } = &mut group[0]
        {
            *trace = Some(reasoning.to_owned());
        }
        items.extend(group);
    }
    items.push(ModelContextItem::assistant_reasoning("old reasoning-only".into()).unwrap());
    items.push(ModelContextItem::user_text("continue task").unwrap());
    let mut latest = exchange("three", EffectState::KnownNotApplied);
    if let ModelContextItem::AssistantCall {
        reasoning: trace, ..
    } = &mut latest[0]
    {
        *trace = Some("recent trace".into());
    }
    items.extend(latest);
    let original = items.clone();

    assert_eq!(
        project_reasoning_replay(&items, ReasoningReplayPolicy::Required),
        original
    );
    let omitted = project_reasoning_replay(&items, ReasoningReplayPolicy::Omit);
    assert_eq!(items, original);
    assert_eq!(omitted.len(), original.len() - 1);
    assert!(omitted.iter().all(|item| item.reasoning().is_none()));
    assert!(context_calls_are_paired(&omitted));

    let recent = project_reasoning_replay(&items, ReasoningReplayPolicy::RecentTurns { turns: 1 });
    assert_eq!(recent.len(), original.len() - 1);
    assert!(matches!(
        recent.last(),
        Some(ModelContextItem::ToolResult { .. })
    ));
    assert!(
        recent
            .iter()
            .any(|item| item.reasoning() == Some("recent trace")),
        "newest assistant group keeps its trace"
    );
    assert!(
        recent
            .iter()
            .all(|item| item.reasoning() != Some("old trace one")
                && item.reasoning() != Some("old trace two")),
        "older traces are omitted"
    );
    assert!(context_calls_are_paired(&recent));
}

#[test]
fn output_projection_keeps_latest_multi_call_group_and_provider_reasoning() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    let mut old = exchange("old", EffectState::Unknown);
    if let ModelContextItem::AssistantCall { reasoning, .. } = &mut old[0] {
        *reasoning = Some("provider-required reasoning".to_owned());
    }
    if let ModelContextItem::ToolResult { outcome, .. } = &mut old[1] {
        *outcome = nxa_core::ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::Unknown,
            Evidence::HostObserved,
            "x".repeat(4096),
            false,
        )
        .unwrap();
    }
    items.extend(old);
    let first = exchange("latest-read", EffectState::KnownNotApplied);
    let second = exchange("latest-exec", EffectState::Unknown);
    items.extend([
        first[0].clone(),
        second[0].clone(),
        first[1].clone(),
        second[1].clone(),
    ]);
    let projected = project_old_tool_outputs(&items, 1).unwrap();
    assert_eq!(projected[1], items[1]);
    assert_ne!(projected[2], items[2]);
    assert_eq!(&projected[3..], &items[3..]);
    assert!(context_calls_are_paired(&projected));
}

#[test]
fn emergency_projection_preserves_latest_group_metadata_and_pending_records() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    let mut first = exchange("first", EffectState::Unknown);
    let mut second = exchange("second", EffectState::Unknown);
    for group in [&mut first, &mut second] {
        if let ModelContextItem::ToolResult { outcome, .. } = &mut group[1] {
            *outcome = nxa_core::ToolOutcome::new(
                ExecutionStatus::TimedOut,
                EffectState::Unknown,
                Evidence::Uncertain,
                "中文".repeat(4000),
                true,
            )
            .unwrap();
        }
    }
    items.extend([
        first[0].clone(),
        second[0].clone(),
        first[1].clone(),
        second[1].clone(),
    ]);
    let original = items.clone();
    assert_eq!(project_old_tool_outputs(&items, 2048).unwrap(), original);
    let projected = project_tool_outputs(&items, 2048, false).unwrap();
    assert_eq!(items, original);
    assert_eq!(&projected[..3], &items[..3]);
    assert!(context_calls_are_paired(&projected));
    for item in &projected[3..] {
        let ModelContextItem::ToolResult { outcome, .. } = item else {
            panic!("result missing")
        };
        assert_eq!(outcome.status(), ExecutionStatus::TimedOut);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
        assert!(outcome.is_truncated());
        assert!(outcome.content().contains("original_output_truncated=true"));
        assert!(outcome.content().len() < 2500);
    }
    items.push(exchange("pending", EffectState::Unknown).remove(0));
    assert_eq!(project_tool_outputs(&items, 2048, false).unwrap(), items);
}

#[test]
fn pinned_effects_do_not_block_later_safe_exchanges() {
    let mut items = vec![ModelContextItem::user_text("current task").unwrap()];
    items.extend(exchange("uncertain", EffectState::Unknown));
    items.extend(exchange("safe", EffectState::KnownNotApplied));
    items.extend(exchange("latest", EffectState::KnownApplied));
    let plan = plan_reduction(&items, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert_eq!(plan.removed, items[3..5]);
    assert_eq!(&plan.items[..3], &items[..3]);
    assert_eq!(&plan.items[3..], &items[5..]);
    assert!(context_calls_are_paired(&plan.items));
    assert!(!history_exchange_effects_certain(&plan.items));

    let projected = project_bounded_history(
        &items,
        0,
        ContextBounds {
            max_items: 5,
            max_bytes: usize::MAX,
            reserved_items: 0,
            reserved_bytes: 0,
        },
    )
    .unwrap();
    assert_eq!(projected.items, plan.items);
}

#[test]
fn uncertain_latest_exchange_does_not_pin_older_safe_exchange() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    items.extend(exchange("safe", EffectState::KnownNotApplied));
    items.extend(exchange("uncertain", EffectState::Unknown));
    let plan = plan_reduction(&items, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert_eq!(plan.removed, items[1..3]);
    assert_eq!(&plan.items[1..], &items[3..]);
}

#[test]
fn pinned_inherited_task_allows_later_history_and_current_task_reduction() {
    let mut items = vec![ModelContextItem::user_text("uncertain old task").unwrap()];
    items.extend(exchange("uncertain", EffectState::Unknown));
    items.push(ModelContextItem::user_text("safe old task").unwrap());
    items.extend(exchange("old-safe", EffectState::KnownNotApplied));
    items.push(ModelContextItem::user_text("current task").unwrap());
    items.extend(exchange("current-safe", EffectState::KnownNotApplied));
    items.extend(exchange("latest", EffectState::KnownNotApplied));
    let plan = plan_reduction(&items, 6, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert_eq!(plan.history_len, 3);
    assert_eq!(&plan.items[..3], &items[..3]);
    assert_eq!(plan.items[3], items[6]);
    assert_eq!(&plan.items[4..], &items[9..]);
    assert_eq!(plan.removed.len(), 5);
    assert!(context_calls_are_paired(&plan.items));
}

#[test]
fn malformed_history_boundaries_and_reused_call_ids_cannot_delete_a_task() {
    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    items.extend(exchange("duplicate", EffectState::KnownNotApplied));
    assert!(removable_exchange(&items, 1).is_none());
    assert!(removable_exchange(&items, items.len()).is_none());
    items.extend(exchange("duplicate", EffectState::KnownNotApplied));
    assert!(!context_calls_are_paired(&items));
    assert!(oldest_removable_exchange(&items).is_none());
    let plan = plan_reduction(&items, 1, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert!(plan.removed.is_empty());
    assert_eq!(plan.items, items);
}

#[test]
fn inherited_history_yields_to_current_task_without_splitting_evidence() {
    let mut items = vec![ModelContextItem::user_text("old task").unwrap()];
    items.extend(exchange("old", EffectState::KnownNotApplied));
    items.push(ModelContextItem::user_text("current task").unwrap());
    let plan = plan_reduction(&items, 3, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert_eq!(plan.removed.len(), 3);
    assert_eq!(plan.history_len, 0);
    assert_eq!(plan.items, items[3..]);
}

#[test]
fn hard_projection_reserves_memory_and_fails_without_mutating_pinned_records() {
    let items = vec![
        ModelContextItem::user_text("old").unwrap(),
        ModelContextItem::assistant_text("old-answer", "x".repeat(128)).unwrap(),
        ModelContextItem::user_text("current").unwrap(),
    ];
    let bounds = ContextBounds {
        max_items: 2,
        max_bytes: 128,
        reserved_items: 1,
        reserved_bytes: 100,
    };
    let plan = project_bounded_history(&items, 2, bounds).unwrap();
    assert_eq!(plan.items, items[2..]);
    assert_eq!(plan.history_len, 0);
    assert_eq!(plan.removed_items, 2);
    assert_eq!(plan.retained_bytes, 107);
    assert!(
        project_bounded_history(
            &items,
            2,
            ContextBounds {
                max_items: 1,
                ..bounds
            }
        )
        .is_none()
    );
    assert_eq!(items.len(), 3);
}

#[test]
fn hard_projection_removes_legacy_notices_without_splitting_calls() {
    let mut items = vec![
        ModelContextItem::user_text("task").unwrap(),
        ModelContextItem::assistant_text(CONTEXT_NOTICE_ITEM_KEY, CONTEXT_NOTICE_TEXT).unwrap(),
    ];
    items.extend(exchange("first", EffectState::KnownNotApplied));
    items.extend(exchange("latest", EffectState::KnownNotApplied));
    let plan = project_bounded_history(
        &items,
        0,
        ContextBounds {
            max_items: 3,
            max_bytes: 10_000,
            reserved_items: 0,
            reserved_bytes: 0,
        },
    )
    .unwrap();
    assert_eq!(plan.items.len(), 3);
    assert_eq!(plan.removed_items, 3);
    assert!(!plan.items.iter().any(is_context_notice));
    assert!(context_calls_are_paired(&plan.items));
}

#[test]
fn recent_retention_tail_scales_and_protects_extra_groups() {
    assert_eq!(recent_retention_tokens(1_000_000, 16_384), 24_000);
    let medium = recent_retention_tokens(131_072, 16_384);
    assert!((15_000..=24_000).contains(&medium));
    assert_eq!(recent_retention_tokens(4_096, 1_024), 491);

    let mut items = vec![ModelContextItem::user_text("task").unwrap()];
    for id in ["one", "two", "three", "four", "five", "six"] {
        let mut group = exchange(id, EffectState::KnownNotApplied);
        if let ModelContextItem::ToolResult { outcome, .. } = &mut group[1] {
            *outcome = ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownNotApplied,
                Evidence::HostObserved,
                "x".repeat(9_000),
                false,
            )
            .unwrap();
        }
        items.extend(group);
    }
    let original = items.clone();
    let legacy =
        plan_summary_reduction(&items, 0, 0, |items| Ok::<_, ()>(items.len() as u64)).unwrap();
    assert_eq!(legacy.removed.len(), 6, "legacy keeps three groups");
    let retained = plan_summary_reduction_with_retention(&items, 0, 0, 12_000, |items| {
        Ok::<_, ()>(items.len() as u64)
    })
    .unwrap();
    assert_eq!(
        retained.removed.len(),
        4,
        "retention protects a fourth recent group"
    );
    assert_eq!(retained.items[1..], original[5..]);
    assert_eq!(items, original);
}

#[test]
fn trigger_and_model_notice_are_explicit_but_unknown_windows_stay_unknown() {
    assert_eq!(output_reserve_tokens(94_208), 23_552);
    assert_eq!(output_reserve_tokens(4_096), 1_024);
    let headroom = compaction_safety_headroom_tokens(1_000_000);
    assert!(!needs_compaction(799_999, 1_000_000, 80, 16_384, headroom));
    assert!(needs_compaction(800_000, 1_000_000, 80, 16_384, headroom));
    assert!(!needs_compaction(950_000, 1_000_000, 99, 16_384, headroom));
    assert!(needs_compaction(975_425, 1_000_000, 99, 16_384, headroom));
    assert_eq!(
        compaction_trigger_tokens(1_000_000, 80, 16_384, 8_192),
        800_000
    );
    assert_eq!(
        compaction_trigger_tokens(131_072, 80, 16_384, 8_192),
        104_857
    );
    let mut settings = ContextManagementSettings::default();
    assert_eq!(
        render_context_note(settings, "existing note"),
        "existing note"
    );
    settings.window = Some(ContextWindow::new(94_208, ContextWindowSource::Configured).unwrap());
    let first = render_context_note(settings, "");
    let second = render_context_note(settings, "");
    assert_eq!(first, second, "the note must not change between turns");
    assert!(!first.contains("occupancy"));
    assert!(first.contains("94208 tokens"));
    assert!(first.contains("trigger 80%, target 10%"));
    assert!(first.contains("heuristic"));
}
