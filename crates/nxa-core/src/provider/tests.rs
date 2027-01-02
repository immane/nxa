use super::*;
use crate::approval::NormalizedArgs;
use crate::ids::M0_REVISION;
use crate::outcomes::{EffectState, Evidence, ExecutionStatus, Usage, UsageFinality};

fn request() -> ModelRequest {
    ModelRequest::new(
        RunId::new("run-1").expect("valid"),
        TurnId::new("turn-1").expect("valid"),
        "test-profile",
        vec![ToolId::new("host_read", M0_REVISION).expect("valid")],
        None,
        1024,
    )
    .expect("valid request builds")
}

#[test]
fn token_output_budget_is_positive_and_independent_of_response_bytes() {
    assert_eq!(request().max_output_tokens(), None);
    assert!(request().with_max_output_tokens(0).is_err());
    let bounded = request().with_max_output_tokens(32_768).unwrap();
    assert_eq!(bounded.output_budget_bytes(), 1024);
    assert_eq!(bounded.max_output_tokens(), Some(32_768));
    assert_eq!(bounded.clone().max_output_tokens(), Some(32_768));
}

#[test]
fn reasoning_is_bounded_per_item_and_in_aggregate_even_for_direct_variants() {
    let exact = "x".repeat(Limits::M0_TEST_TOOL_OUTPUT_BYTES);
    assert!(
        ModelContextItem::assistant_text_with_reasoning("k", "text", Some(exact.clone())).is_ok()
    );
    assert!(
        ModelContextItem::assistant_call_with_reasoning(
            "k",
            "ref",
            test_tool_call(),
            Some(format!("{exact}x"))
        )
        .is_err()
    );
    let invalid = ModelContextItem::AssistantReasoning {
        reasoning: format!("{exact}x"),
    };
    assert_eq!(
        request()
            .with_conversation(vec![invalid])
            .unwrap_err()
            .category(),
        ErrorCategory::ResourceLimit
    );
    let item = ModelContextItem::assistant_reasoning(exact).unwrap();
    assert_eq!(item.payload_bytes(), Limits::M0_TEST_TOOL_OUTPUT_BYTES);
    assert!(
        request()
            .clone()
            .with_conversation(vec![item.clone(); 4])
            .is_ok()
    );
    assert_eq!(
        request()
            .with_conversation(vec![item; 5])
            .unwrap_err()
            .category(),
        ErrorCategory::ResourceLimit
    );
}

fn test_tool_call() -> ToolCall {
    ToolCall::new(
        RunId::new("run-1").expect("valid"),
        TurnId::new("turn-1").expect("valid"),
        CallId::new("call-1").expect("valid"),
        ToolId::new("host_read", M0_REVISION).expect("valid"),
        NormalizedArgs::new(r#"{"path":"src"}"#).expect("valid args"),
    )
}

fn test_outcome() -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownApplied,
        Evidence::HostObserved,
        "listed src",
        false,
    )
    .expect("valid outcome builds")
}

/// Result item with `content_len` bytes of content and fixed identities:
/// `call-1` (6) + `item-1` (6) + `prov-ref-1` (10) + `host_read` (9).
fn result_item(content_len: usize) -> ModelContextItem {
    ModelContextItem::tool_result(
        CallId::new("call-1").expect("valid"),
        "item-1",
        "prov-ref-1",
        ToolId::new("host_read", M0_REVISION).expect("valid"),
        ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            "x".repeat(content_len),
            false,
        )
        .expect("bounded outcome content"),
    )
    .expect("bounded result item")
}

#[test]
fn request_rejects_missing_or_infinite_budget() {
    assert!(
        ModelRequest::new(
            RunId::new("run-1").expect("valid"),
            TurnId::new("turn-1").expect("valid"),
            "p",
            vec![],
            None,
            0,
        )
        .is_err()
    );
}

#[test]
fn credential_reference_names_but_never_carries_secrets() {
    assert!(CredentialRef::new("payments-prod-key").is_ok());
    assert!(CredentialRef::new("").is_err());
    assert!(CredentialRef::new("x".repeat(MAX_CREDENTIAL_REF_LEN + 1)).is_err());
}

#[test]
fn only_turn_finished_or_failed_are_terminal() {
    let usage = Usage::new(None, None, UsageFinality::Provisional);
    let finished = TurnFinished::new(crate::outcomes::FinishReason::Stop, usage, None);
    let events = [
        ProviderEvent::TextDelta {
            item_key: "item-0".to_owned(),
            text: "hi".to_owned(),
        },
        ProviderEvent::Usage(usage),
        ProviderEvent::TurnFinished(finished),
    ];
    let terminal: Vec<&ProviderEvent> = events.iter().filter(|event| event.is_terminal()).collect();
    assert_eq!(terminal.len(), 1);
    let _ = request();
}

#[test]
fn legacy_snapshot_cancellation_still_maps_to_explicit_outcome() {
    let context = ProviderContext::new(Duration::from_secs(60), true, None);
    assert!(context.is_cancelled());
    assert!(context.check_not_cancelled().is_err());
    assert_eq!(
        context
            .check_active()
            .expect_err("snapshot cancels")
            .category(),
        ErrorCategory::Cancelled
    );
    let live = ProviderContext::new(Duration::from_secs(60), false, None);
    assert!(live.check_not_cancelled().is_ok());
}

#[test]
fn live_control_observes_cancellation_and_evaluable_deadline() {
    let token = CancellationToken::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    let context = ProviderContext::new(Duration::from_secs(300), false, None)
        .with_control(token.clone(), deadline);
    assert_eq!(context.deadline(), Some(deadline));
    assert!(!context.is_cancelled());
    context.check_active().expect("live control is active");

    token.cancel();
    assert!(
        context.is_cancelled(),
        "token is re-read after construction"
    );
    assert_eq!(
        context.check_active().expect_err("live cancel").category(),
        ErrorCategory::Cancelled
    );

    let past = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .expect("test clock has history");
    let expired = ProviderContext::new(Duration::from_secs(300), false, None)
        .with_control(CancellationToken::new(), past);
    assert!(!expired.is_cancelled());
    assert_eq!(
        expired
            .check_active()
            .expect_err("deadline passed")
            .category(),
        ErrorCategory::Timeout
    );
}

#[test]
fn context_item_bounds_reject_empty_and_oversize_refs() {
    assert!(ItemKey::new("").is_err());
    assert!(ItemKey::new("k".repeat(MAX_ITEM_KEY_LEN + 1)).is_err());
    assert!(ProviderRef::new("").is_err());
    assert!(ProviderRef::new("r".repeat(MAX_PROVIDER_REF_LEN + 1)).is_err());
    assert!(ModelContextItem::user_text("").is_err());
    assert!(ModelContextItem::assistant_text("item-0", "").is_err());
    assert!(ModelContextItem::assistant_call("item-0", "prov-ref-0", test_tool_call()).is_ok());
}

#[test]
fn conversation_bounds_count_and_aggregate_bytes() {
    let base = request();
    let accepted = base
        .clone()
        .with_conversation(vec![
            ModelContextItem::user_text("hello").expect("valid text"),
        ])
        .expect("bounded conversation builds");
    assert_eq!(accepted.conversation().len(), 1);

    let too_many: Vec<ModelContextItem> = (0..=MAX_CONVERSATION_ITEMS)
        .map(|_| ModelContextItem::user_text("x").expect("valid text"))
        .collect();
    assert_eq!(
        base.clone()
            .with_conversation(too_many)
            .expect_err("count bound rejects")
            .category(),
        ErrorCategory::ResourceLimit
    );

    let oversize: Vec<ModelContextItem> = (0..5)
        .map(|_| {
            ModelContextItem::user_text("x".repeat(Limits::M0_TEST_TOOL_OUTPUT_BYTES))
                .expect("bounded text")
        })
        .collect();
    assert!(
        oversize
            .iter()
            .map(ModelContextItem::payload_bytes)
            .sum::<usize>()
            > MAX_CONVERSATION_BYTES
    );
    assert_eq!(
        base.clone()
            .with_conversation(oversize)
            .expect_err("aggregate bound rejects")
            .category(),
        ErrorCategory::ResourceLimit
    );
}

#[test]
fn conversation_preserves_call_and_result_correlations() {
    let call = test_tool_call();
    let assistant = ModelContextItem::assistant_call("item-1", "prov-ref-1", call.clone())
        .expect("valid assistant call");
    let result = ModelContextItem::tool_result(
        call.call().clone(),
        "item-1",
        "prov-ref-1",
        call.tool().clone(),
        test_outcome(),
    )
    .expect("valid result");
    let request = request()
        .with_conversation(vec![assistant, result])
        .expect("bounded conversation builds");
    assert_eq!(request.conversation().len(), 2);

    match &request.conversation()[0] {
        ModelContextItem::AssistantCall {
            item_key,
            provider_ref,
            call: carried,
            reasoning,
        } => {
            assert_eq!(item_key.as_str(), "item-1");
            assert_eq!(provider_ref.as_str(), "prov-ref-1");
            assert_eq!(carried.call(), call.call());
            assert_eq!(carried.tool(), call.tool());
            assert_eq!(reasoning, &None);
        }
        other => panic!("unexpected conversation item {other:?}"),
    }
    match &request.conversation()[1] {
        ModelContextItem::ToolResult {
            call: result_call,
            item_key,
            provider_ref,
            tool,
            outcome,
        } => {
            assert_eq!(result_call, call.call(), "host call identity preserved");
            assert_eq!(item_key.as_str(), "item-1");
            assert_eq!(provider_ref.as_str(), "prov-ref-1");
            assert_eq!(tool, call.tool(), "tool identity plus revision preserved");
            assert_eq!(outcome.status(), ExecutionStatus::Succeeded);
        }
        other => panic!("unexpected conversation item {other:?}"),
    }
}

#[test]
fn payload_bytes_counts_all_owned_identities() {
    let call = test_tool_call();
    let assistant = ModelContextItem::assistant_call("item-1", "prov-ref-1", call.clone())
        .expect("valid assistant call");
    assert_eq!(
        assistant.payload_bytes(),
        "item-1".len()
            + "prov-ref-1".len()
            + "run-1".len()
            + "turn-1".len()
            + "call-1".len()
            + "host_read".len()
            + r#"{"path":"src"}"#.len(),
        "assistant call counts item key, provider ref, run, turn, call, tool name, args"
    );
    assert_eq!(
        result_item("listed src".len()).payload_bytes(),
        "call-1".len()
            + "item-1".len()
            + "prov-ref-1".len()
            + "host_read".len()
            + "listed src".len(),
        "result counts host call, item key, provider ref, tool name, content"
    );
}

#[test]
fn conversation_aggregate_cap_includes_owned_metadata() {
    // Owned metadata per result item beyond content: call-1 (6) +
    // item-1 (6) + prov-ref-1 (10) + host_read (9) = 31 bytes.
    const METADATA_BYTES: usize = 31;
    let exact: Vec<ModelContextItem> = (0..4)
        .map(|_| result_item((MAX_CONVERSATION_BYTES / 4) - METADATA_BYTES))
        .collect();
    assert_eq!(
        exact
            .iter()
            .map(ModelContextItem::payload_bytes)
            .sum::<usize>(),
        MAX_CONVERSATION_BYTES,
        "aggregate includes owned metadata and lands exactly on the cap"
    );
    request()
        .with_conversation(exact)
        .expect("aggregate at the cap is accepted");

    // A set whose content plus key/ref bytes were once under the cap:
    // the host call and tool-name metadata omitted from the old count
    // pushes it over, so it must now be rejected.
    let undercounted: Vec<ModelContextItem> = (0..4)
        .map(|_| result_item((MAX_CONVERSATION_BYTES / 4) - 24))
        .collect();
    assert!(
        undercounted
            .iter()
            .map(ModelContextItem::payload_bytes)
            .sum::<usize>()
            > MAX_CONVERSATION_BYTES
    );
    assert_eq!(
        request()
            .with_conversation(undercounted)
            .expect_err("metadata-inclusive aggregate rejects")
            .category(),
        ErrorCategory::ResourceLimit
    );
}

#[test]
fn tool_definition_bytes_include_tool_id_name() {
    assert_eq!(tool_definitions_bytes(&[]), 0);
    let spec = ToolSpec::new(
        ToolId::new("host_read", M0_REVISION).expect("valid"),
        "read files",
        r#"{"type":"object"}"#,
    )
    .expect("valid spec");
    assert_eq!(
        tool_definitions_bytes(std::slice::from_ref(&spec)),
        "host_read".len() + "read files".len() + r#"{"type":"object"}"#.len(),
        "identity name is part of the aggregate"
    );
    assert_eq!(tool_definitions_bytes(std::slice::from_ref(&spec)), 36);
}

#[test]
fn tool_definitions_are_bounded_and_exposed() {
    let spec = ToolSpec::new(
        ToolId::new("host_read", M0_REVISION).expect("valid"),
        "read files",
        r#"{"type":"object"}"#,
    )
    .expect("valid spec");
    let base = request()
        .with_tool_definitions(vec![spec.clone()])
        .expect("bounded definitions build");
    assert_eq!(base.tool_definitions(), std::slice::from_ref(&spec));

    let too_many: Vec<ToolSpec> = (0..=MAX_TOOL_DEFINITIONS)
        .map(|index| {
            ToolSpec::new(
                ToolId::new(format!("tool_{index}"), M0_REVISION).expect("valid"),
                "description",
                r#"{"type":"object"}"#,
            )
            .expect("valid spec")
        })
        .collect();
    assert_eq!(
        request()
            .with_tool_definitions(too_many)
            .expect_err("count bound rejects")
            .category(),
        ErrorCategory::ResourceLimit
    );
}

struct MinimalProvider;

#[test]
fn context_configuration_is_optional_request_metadata() {
    use crate::{ContextManagementSettings, ContextWindow, ContextWindowSource};
    assert_eq!(
        MinimalProvider.context_management(),
        ContextManagementSettings::default()
    );
    assert_eq!(
        request().context_management(),
        ContextManagementSettings::default()
    );
    let settings = ContextManagementSettings {
        window: Some(ContextWindow::new(94_208, ContextWindowSource::Configured).unwrap()),
        ..Default::default()
    };
    let request = request().with_context_management(settings);
    assert_eq!(request.clone().context_management(), settings);
    assert_eq!(request.rendered_instructions(), None);
    assert!(request.conversation().is_empty());
}

impl ProviderPort for MinimalProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            text: true,
            streaming: false,
            tool_calls: false,
            structured_output: false,
            usage_reporting: false,
            max_context_items: None,
            max_output_bytes: None,
        }
    }

    fn stream(&self, _request: &ModelRequest, _context: &ProviderContext) -> Vec<ProviderEvent> {
        Vec::new()
    }
}

#[test]
fn provider_defaults_are_stable_for_compatibility_matching() {
    let provider = MinimalProvider;
    assert_eq!(
        provider.adapter_identity(),
        DEFAULT_ADAPTER_IDENTITY,
        "reserved default is stable"
    );
    assert_eq!(provider.continuation_scope("profile-a"), "profile-a");
    assert_ne!(
        provider.continuation_scope("profile-a"),
        provider.continuation_scope("profile-b"),
        "distinct profiles never share a default scope"
    );
    assert!(
        !provider.supports_incremental_streaming(),
        "the default sink replays after completion, never early"
    );
}

#[test]
fn default_sink_replays_the_completed_prefix_without_the_terminal() {
    use std::sync::{Arc, Mutex};
    struct FixedProvider;
    impl ProviderPort for FixedProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            MinimalProvider.capabilities()
        }

        fn stream(
            &self,
            _request: &ModelRequest,
            _context: &ProviderContext,
        ) -> Vec<ProviderEvent> {
            vec![
                ProviderEvent::ReasoningDelta {
                    text: "hidden trace".to_owned(),
                },
                ProviderEvent::ToolCallReady(
                    CallCandidate::new("item-1", "ref-1", "host_read", "{}").unwrap(),
                ),
                ProviderEvent::TextDelta {
                    item_key: "item-0".to_owned(),
                    text: "hi".to_owned(),
                },
                ProviderEvent::TurnFinished(TurnFinished::new(
                    crate::outcomes::FinishReason::Stop,
                    Usage::new(None, None, UsageFinality::Final),
                    None,
                )),
            ]
        }
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let pushed = Arc::clone(&seen);
    let sink = move |event: ProviderEvent| {
        pushed.lock().expect("sink log writable").push(event);
    };
    let batch = FixedProvider.stream_with_sink(
        &request(),
        &ProviderContext::new(Duration::from_secs(60), false, None),
        &sink,
    );
    assert_eq!(batch.len(), 4, "the returned batch stays authoritative");
    let seen = seen.lock().expect("sink log readable");
    assert_eq!(
        seen.len(),
        2,
        "reasoning and text travel the default sink, but candidates and terminals do not"
    );
    assert!(matches!(
        &seen[0],
        ProviderEvent::ReasoningDelta { text } if text == "hidden trace"
    ));
    assert!(
        matches!(
            &seen[1],
            ProviderEvent::TextDelta { item_key, text }
            if item_key == "item-0" && text == "hi"
        ),
        "the replayed prefix preserves content and order"
    );
}
