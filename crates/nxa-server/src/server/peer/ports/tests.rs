use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use nxa_core::{
    CallId, CancellationToken, CredentialRef, ModelInstructions, NormalizedArgs, RunId, SessionId,
    TurnId,
};

type RecordedCall = (String, Value, Duration);
type Responder = Box<dyn Fn(&str, &Value) -> Option<Value> + Send + Sync>;

struct FakePeer {
    live: Arc<AtomicBool>,
    capabilities: Vec<&'static str>,
    calls: Mutex<Vec<RecordedCall>>,
    responder: Responder,
}

impl FakePeer {
    fn new<F>(live: Arc<AtomicBool>, capabilities: &[&'static str], responder: F) -> Arc<Self>
    where
        F: Fn(&str, &Value) -> Option<Value> + Send + Sync + 'static,
    {
        Arc::new(Self {
            live,
            capabilities: capabilities.to_vec(),
            calls: Mutex::new(Vec::new()),
            responder: Box::new(responder),
        })
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().expect("calls lockable").clone()
    }
}

impl PeerCallbacks for FakePeer {
    fn has(&self, capability: &str) -> bool {
        self.capabilities.contains(&capability)
    }

    fn live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    fn call(&self, capability: &str, payload: Value, timeout: Duration) -> Option<Value> {
        self.calls.lock().expect("calls lockable").push((
            capability.to_owned(),
            payload.clone(),
            timeout,
        ));
        (self.responder)(capability, &payload)
    }
}

fn final_usage() -> Value {
    json!({
        "input_tokens": 3,
        "output_tokens": 4,
        "cache_read_input_tokens": null,
        "cache_write_input_tokens": null,
        "finality": "final",
    })
}

fn model_request() -> ModelRequest {
    let tool_id = ToolId::new("peer_probe", M0_REVISION).expect("tool id");
    let continuation = ContinuationData::new(PROVIDER_ADAPTER_IDENTITY, "profile-a", vec![1, 2, 3])
        .expect("continuation");
    let spec = ToolSpec::new(
        tool_id.clone(),
        "peer probe",
        r#"{"type":"object","properties":{},"additionalProperties":false}"#,
    )
    .expect("tool spec");
    ModelRequest::new(
        RunId::new("run-1").expect("run id"),
        TurnId::new("turn-1").expect("turn id"),
        "profile-a",
        vec![tool_id],
        Some(continuation),
        1024,
    )
    .expect("request")
    .with_session(SessionId::new("session-1").expect("session id"))
    .with_max_output_tokens(512)
    .expect("max output tokens")
    .with_reasoning_effort(nxa_core::ReasoningEffort::Low)
    .with_instructions(ModelInstructions::new("agent", "environment").expect("instructions"))
    .expect("instructions accepted")
    .with_tool_definitions(vec![spec])
    .expect("tool definitions accepted")
    .with_conversation(vec![
        ModelContextItem::user_text("hello").expect("user text"),
        ModelContextItem::assistant_text_with_reasoning(
            "item-1",
            "answer",
            Some("thinking".to_owned()),
        )
        .expect("assistant text"),
    ])
    .expect("conversation accepted")
}

fn provider_context(token: CancellationToken, deadline: Instant) -> ProviderContext {
    ProviderContext::new(Duration::ZERO, false, None).with_control(token, deadline)
}

fn tool_spec() -> ToolSpec {
    ToolSpec::new(
        ToolId::new("peer_probe", M0_REVISION).expect("tool id"),
        "peer probe",
        r#"{"type":"object","properties":{},"additionalProperties":false}"#,
    )
    .expect("tool spec")
}

fn tool_call(spec: &ToolSpec) -> ToolCall {
    ToolCall::new(
        RunId::new("run-1").expect("run id"),
        TurnId::new("turn-1").expect("turn id"),
        CallId::new("call-1").expect("call id"),
        spec.id().clone(),
        NormalizedArgs::new(r#"{"value":"x"}"#).expect("args"),
    )
}

fn tool_context(budget: usize) -> ToolContext {
    let scope = ApprovedScope::new("project-read").expect("scope");
    ToolContext::new(budget, Duration::ZERO, false, scope)
        .expect("tool context")
        .with_control(
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(5),
        )
}

fn tool_adapter(peer: Arc<dyn PeerCallbacks>, capability: &'static str) -> ToolAdapter {
    ToolAdapter {
        peer,
        backend: "peer-backend".to_owned(),
        spec: tool_spec(),
        capability,
        timeout: Duration::from_secs(5),
    }
}

fn actions(calls: &[RecordedCall]) -> Vec<&str> {
    calls
        .iter()
        .filter_map(|call| call.1.get("action").and_then(Value::as_str))
        .collect()
}

#[test]
fn empty_provider_request_preserves_array_and_null_fields() {
    let request = ModelRequest::new(
        RunId::new("run-1").unwrap(),
        TurnId::new("turn-1").unwrap(),
        "profile-a",
        Vec::new(),
        None,
        1024,
    )
    .unwrap();
    let encoded = encode_model_request(&request);
    for key in ["enabled_tools", "tool_definitions", "conversation"] {
        assert_eq!(encoded[key], json!([]));
    }
    assert_eq!(encoded.get("continuation"), Some(&Value::Null));
}

#[test]
fn provider_streams_pull_chunks_and_requires_close() {
    let live = Arc::new(AtomicBool::new(true));
    let pulls = Arc::new(AtomicUsize::new(0));
    let peer_pulls = Arc::clone(&pulls);
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[PROVIDER_CAPABILITY],
        move |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"stream": "stream-1"})),
            "pull" => match peer_pulls.fetch_add(1, Ordering::SeqCst) {
                0 => Some(json!({
                    "stream": "stream-1",
                    "events": [{"type": "text_delta", "item_key": "item-1", "text": "hel"}],
                    "done": false,
                })),
                1 => Some(json!({
                    "stream": "stream-1",
                    "events": [
                        {"type": "text_delta", "item_key": "item-1", "text": "lo"},
                        {
                            "type": "turn_finished",
                            "reason": "stop",
                            "usage": final_usage(),
                            "continuation": null,
                        },
                    ],
                    "done": true,
                })),
                _ => None,
            },
            "close" => Some(json!({"stream": "stream-1", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let context = ProviderContext::new(
        Duration::ZERO,
        false,
        Some(CredentialRef::new("UNLISTED_SECRET_ENV").expect("credential reference")),
    )
    .with_control(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let seen: Arc<Mutex<Vec<ProviderEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_seen = Arc::clone(&seen);
    let sink = move |event: ProviderEvent| {
        sink_seen.lock().expect("sink lockable").push(event);
    };
    let events = adapter.stream_with_sink(&model_request(), &context, &sink);
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[2],
        ProviderEvent::TurnFinished(done)
            if done.reason() == FinishReason::Stop
                && done.usage().finality() == UsageFinality::Final
    ));
    let seen = seen.lock().expect("sink lockable");
    assert_eq!(seen.len(), 2);
    assert!(
        seen.iter()
            .all(|event| matches!(event, ProviderEvent::TextDelta { .. }))
    );
    let calls = peer.calls();
    assert_eq!(actions(&calls), vec!["open", "pull", "pull", "close"]);
    assert!(calls.iter().all(|call| call.0 == PROVIDER_CAPABILITY));
    assert!(
        calls[..3]
            .iter()
            .all(|call| !call.2.is_zero() && call.2 <= CALLBACK_TIMEOUT)
    );
    assert_eq!(calls[3].2, CLEANUP_TIMEOUT);
    let request = &calls[0].1["request"];
    assert_eq!(request["run"], json!("run-1"));
    assert_eq!(request["session"], json!("session-1"));
    assert_eq!(request["max_output_tokens"], json!(512));
    assert_eq!(request["reasoning_effort"], json!("low"));
    assert_eq!(request["continuation"]["bytes_hex"], json!("010203"));
    assert_eq!(request["conversation"][0]["type"], json!("user_text"));
    assert_eq!(request["tool_definitions"][0]["name"], json!("peer_probe"));
    let open_text = serde_json::to_string(&calls[0].1).expect("open payload serializes");
    assert!(!open_text.contains("UNLISTED_SECRET_ENV"));
    assert!(adapter.supports_incremental_streaming());
    assert_eq!(adapter.adapter_identity(), PROVIDER_ADAPTER_IDENTITY);
}

#[test]
fn provider_pending_pull_waits_and_then_accepts_terminal() {
    let live = Arc::new(AtomicBool::new(true));
    let pulls = Arc::new(AtomicUsize::new(0));
    let peer_pulls = Arc::clone(&pulls);
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[PROVIDER_CAPABILITY],
        move |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"stream": "stream-2"})),
            "pull" => match peer_pulls.fetch_add(1, Ordering::SeqCst) {
                0 => Some(json!({"stream": "stream-2", "pending": true})),
                1 => Some(json!({
                    "stream": "stream-2",
                    "events": [{
                        "type": "turn_finished",
                        "reason": "stop",
                        "usage": final_usage(),
                        "continuation": null,
                    }],
                    "done": true,
                })),
                _ => None,
            },
            "close" => Some(json!({"stream": "stream-2", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let context = provider_context(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let events = adapter.stream(&model_request(), &context);
    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::TurnFinished(done)] if done.reason() == FinishReason::Stop
    ));
    assert_eq!(
        actions(&peer.calls()),
        vec!["open", "pull", "pull", "close"]
    );
}

#[test]
fn provider_loss_and_close_failure_fail_closed() {
    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[PROVIDER_CAPABILITY],
        |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"stream": "stream-3"})),
            "pull" => None,
            "close" => Some(json!({"stream": "stream-3", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let context = provider_context(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let events = adapter.stream(&model_request(), &context);
    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Unavailable
    ));
    assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);

    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[PROVIDER_CAPABILITY],
        |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"stream": "stream-4"})),
            "pull" => Some(json!({
                "stream": "stream-4",
                "events": [{
                    "type": "turn_finished",
                    "reason": "stop",
                    "usage": final_usage(),
                    "continuation": null,
                }],
                "done": true,
            })),
            "close" => None,
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let events = adapter.stream(&model_request(), &context);
    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Unavailable
    ));
    assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
}

#[test]
fn provider_malformed_chunk_fails_closed_and_closes() {
    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[PROVIDER_CAPABILITY],
        |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"stream": "stream-5"})),
            "pull" => Some(json!({
                "stream": "stream-5",
                "events": [{
                    "type": "text_delta",
                    "item_key": "item-1",
                    "text": "x",
                    "extra": true,
                }],
                "done": true,
            })),
            "close" => Some(json!({"stream": "stream-5", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let context = provider_context(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let events = adapter.stream(&model_request(), &context);
    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Protocol
    ));
    assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
}

#[test]
fn provider_cancellation_is_prompt_and_closes_once() {
    let live = Arc::new(AtomicBool::new(true));
    let token = CancellationToken::new();
    let peer_token = token.clone();
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[PROVIDER_CAPABILITY],
        move |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"stream": "stream-6"})),
            "pull" => {
                peer_token.cancel();
                Some(json!({"stream": "stream-6", "pending": true}))
            }
            "close" => Some(json!({"stream": "stream-6", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let context = provider_context(token, Instant::now() + Duration::from_secs(5));
    let started = Instant::now();
    let events = adapter.stream(&model_request(), &context);
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Cancelled
    ));
    assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
}

#[test]
fn provider_pre_cancelled_and_unsupported_make_no_callbacks() {
    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(Arc::clone(&live), &[PROVIDER_CAPABILITY], |_, _| {
        panic!("pre-cancelled provider must not call the peer")
    });
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let token = CancellationToken::new();
    token.cancel();
    let context = provider_context(token, Instant::now() + Duration::from_secs(5));
    let events = adapter.stream(&model_request(), &context);
    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Cancelled
    ));
    assert!(peer.calls().is_empty());

    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(live, &[], |_, _| {
        panic!("unsupported provider must not call the peer")
    });
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let context = provider_context(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let events = adapter.stream(&model_request(), &context);
    assert!(matches!(
        events.as_slice(),
        [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Unavailable
    ));
    assert!(peer.calls().is_empty());
}

#[test]
fn provider_failed_event_is_a_closed_terminal_failure() {
    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[PROVIDER_CAPABILITY],
        |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"stream": "stream-7"})),
            "pull" => Some(json!({
                "stream": "stream-7",
                "events": [{
                    "type": "failed",
                    "error": {
                        "category": "rate-limited",
                        "retry": "retry_after_backoff",
                        "message": "upstream busy",
                    },
                }],
                "done": true,
            })),
            "close" => Some(json!({"stream": "stream-7", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = ProviderAdapter {
        peer: callbacks,
        timeout: Duration::from_secs(5),
    };
    let context = provider_context(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let events = adapter.stream(&model_request(), &context);
    match events.as_slice() {
        [ProviderEvent::Failed(error)] => {
            assert_eq!(error.category(), ErrorCategory::RateLimited);
            assert_eq!(error.retry(), RetryGuidance::RetryAfterBackoff);
            assert_eq!(error.message(), "upstream busy");
        }
        _ => panic!("expected one failed terminal event"),
    }
    assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
}

#[test]
fn tool_and_backend_stream_invoke_outcomes_and_close() {
    for capability in [TOOL_CAPABILITY, BACKEND_CAPABILITY] {
        let live = Arc::new(AtomicBool::new(true));
        let spec = tool_spec();
        let tool_name = spec.id().name().to_owned();
        let peer = FakePeer::new(
            Arc::clone(&live),
            &[capability],
            move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                "open" => Some(json!({"handle": "handle-1"})),
                "pull" => Some(json!({
                    "handle": "handle-1",
                    "outcome": {
                        "tool": tool_name.as_str(),
                        "revision": 0,
                        "status": "succeeded",
                        "effect": "known_applied",
                        "content": "ok",
                        "truncated": false,
                    },
                })),
                "close" => Some(json!({"handle": "handle-1", "closed": true})),
                _ => None,
            },
        );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, capability);
        let call = tool_call(&spec);
        let context = tool_context(4096);
        let outcome = adapter.execute(&call, &context);
        assert_eq!(outcome.status(), ExecutionStatus::Succeeded);
        assert_eq!(outcome.effect(), EffectState::KnownApplied);
        assert_eq!(outcome.evidence(), Evidence::PluginReported);
        assert_eq!(outcome.content(), "ok");
        assert!(!outcome.is_truncated());
        let calls = peer.calls();
        assert_eq!(actions(&calls), vec!["open", "pull", "close"]);
        assert!(calls.iter().all(|call| call.0 == capability));
        assert!(
            calls[..2]
                .iter()
                .all(|call| !call.2.is_zero() && call.2 <= CALLBACK_TIMEOUT)
        );
        assert_eq!(calls[2].2, CLEANUP_TIMEOUT);
        let open = &calls[0].1;
        assert_eq!(open["backend"], json!("peer-backend"));
        assert_eq!(open["tool"], json!("peer_probe"));
        assert_eq!(open["revision"], json!(0));
        assert_eq!(open["call"]["arguments_json"], json!(r#"{"value":"x"}"#));
        assert_eq!(open["scope"], json!("project-read"));
        assert_eq!(open["output_budget_bytes"], json!(4096));
        assert!(
            open["timeout_ms"]
                .as_u64()
                .is_some_and(|millis| millis > 0 && millis <= 5000)
        );
        assert!(adapter.available());
        assert_eq!(adapter.availability(), ToolAvailability::Revocable);
        assert_eq!(adapter.backend_state(), BackendState::Ready);
    }
}

#[test]
fn tool_outcome_is_budgeted_and_peer_cannot_supply_evidence() {
    let live = Arc::new(AtomicBool::new(true));
    let spec = tool_spec();
    let tool_name = spec.id().name().to_owned();
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[TOOL_CAPABILITY],
        move |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"handle": "handle-2"})),
            "pull" => Some(json!({
                "handle": "handle-2",
                "outcome": {
                    "tool": tool_name.as_str(),
                    "revision": 0,
                    "status": "succeeded",
                    "effect": "known_applied",
                    "content": "abcdef",
                    "truncated": false,
                },
            })),
            "close" => Some(json!({"handle": "handle-2", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
    let outcome = adapter.execute(&tool_call(&spec), &tool_context(3));
    assert_eq!(outcome.content(), "abc");
    assert!(outcome.is_truncated());
    assert_eq!(outcome.evidence(), Evidence::PluginReported);

    let live = Arc::new(AtomicBool::new(true));
    let spec = tool_spec();
    let tool_name = spec.id().name().to_owned();
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[TOOL_CAPABILITY],
        move |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"handle": "handle-3"})),
            "pull" => Some(json!({
                "handle": "handle-3",
                "outcome": {
                    "tool": tool_name.as_str(),
                    "revision": 0,
                    "status": "succeeded",
                    "effect": "known_applied",
                    "evidence": "host_observed",
                    "content": "ok",
                    "truncated": false,
                },
            })),
            "close" => Some(json!({"handle": "handle-3", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
    let outcome = adapter.execute(&tool_call(&spec), &tool_context(4096));
    assert_eq!(outcome.status(), ExecutionStatus::Interrupted);
    assert_eq!(outcome.effect(), EffectState::Unknown);
    assert_eq!(outcome.evidence(), Evidence::Uncertain);
    assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
}

#[test]
fn tool_loss_malformed_and_close_failure_are_uncertain() {
    for close_works in [true, false] {
        let live = Arc::new(AtomicBool::new(true));
        let spec = tool_spec();
        let tool_name = spec.id().name().to_owned();
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[TOOL_CAPABILITY],
                move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"handle": "handle-4"})),
                    "pull" if close_works => Some(json!({
                        "handle": "handle-4",
                        "outcome": {
                            "tool": tool_name.as_str(),
                            "revision": 0,
                            "status": "succeeded",
                            "effect": "known_applied",
                            "content": "ok",
                            "truncated": false,
                        },
                    })),
                    "pull" => None,
                    "close" if close_works => None,
                    "close" => Some(json!({"handle": "handle-4", "closed": true})),
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let outcome = adapter.execute(&tool_call(&spec), &tool_context(4096));
        assert_eq!(outcome.status(), ExecutionStatus::Interrupted);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
    }
}

#[test]
fn tool_cancellation_is_prompt_and_cleanup_runs() {
    let live = Arc::new(AtomicBool::new(true));
    let token = CancellationToken::new();
    let peer_token = token.clone();
    let spec = tool_spec();
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[TOOL_CAPABILITY],
        move |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"handle": "handle-5"})),
            "pull" => {
                peer_token.cancel();
                Some(json!({"handle": "handle-5", "pending": true}))
            }
            "close" => Some(json!({"handle": "handle-5", "closed": true})),
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
    let scope = ApprovedScope::new("project-read").expect("scope");
    let context = ToolContext::new(4096, Duration::ZERO, false, scope)
        .expect("context")
        .with_control(token, Instant::now() + Duration::from_secs(5));
    let started = Instant::now();
    let outcome = adapter.execute(&tool_call(&spec), &context);
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(outcome.status(), ExecutionStatus::Cancelled);
    assert_eq!(outcome.effect(), EffectState::Unknown);
    assert_eq!(outcome.evidence(), Evidence::Uncertain);
    assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
}

#[test]
fn tool_loss_of_connection_stops_dispatch_without_a_close_callback() {
    let live = Arc::new(AtomicBool::new(true));
    let peer_live = Arc::clone(&live);
    let peer = FakePeer::new(
        Arc::clone(&live),
        &[TOOL_CAPABILITY],
        move |_, payload| match payload.get("action").and_then(Value::as_str)? {
            "open" => Some(json!({"handle": "handle-6"})),
            "pull" => {
                peer_live.store(false, Ordering::SeqCst);
                Some(json!({"handle": "handle-6", "pending": true}))
            }
            _ => None,
        },
    );
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
    let outcome = adapter.execute(&tool_call(&tool_spec()), &tool_context(4096));
    assert_eq!(outcome.status(), ExecutionStatus::Interrupted);
    assert_eq!(outcome.effect(), EffectState::Unknown);
    assert_eq!(outcome.evidence(), Evidence::Uncertain);
    assert_eq!(actions(&peer.calls()), vec!["open", "pull"]);
    assert!(!adapter.available());
    assert_eq!(adapter.availability(), ToolAvailability::Revoked);
    assert_eq!(adapter.backend_state(), BackendState::Unavailable);
    assert!(
        adapter
            .bind_dispatch_scope(ApprovedScope::new("project-read").expect("scope"))
            .is_none()
    );
}

#[test]
fn tool_pre_dispatch_checks_make_no_callbacks() {
    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(Arc::clone(&live), &[], |_, _| {
        panic!("unsupported tool must not call the peer")
    });
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
    let spec = tool_spec();
    let outcome = adapter.execute(&tool_call(&spec), &tool_context(4096));
    assert_eq!(outcome.status(), ExecutionStatus::Denied);
    assert_eq!(outcome.effect(), EffectState::NotStarted);
    assert!(peer.calls().is_empty());

    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(Arc::clone(&live), &[TOOL_CAPABILITY], |_, _| {
        panic!("pre-cancelled tool must not call the peer")
    });
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
    let token = CancellationToken::new();
    token.cancel();
    let scope = ApprovedScope::new("project-read").expect("scope");
    let context = ToolContext::new(4096, Duration::ZERO, false, scope)
        .expect("context")
        .with_control(token, Instant::now() + Duration::from_secs(5));
    let outcome = adapter.execute(&tool_call(&spec), &context);
    assert_eq!(outcome.status(), ExecutionStatus::Cancelled);
    assert_eq!(outcome.effect(), EffectState::NotStarted);
    assert_eq!(outcome.evidence(), Evidence::HostObserved);
    assert!(peer.calls().is_empty());

    let live = Arc::new(AtomicBool::new(true));
    let peer = FakePeer::new(Arc::clone(&live), &[TOOL_CAPABILITY], |_, _| {
        panic!("mismatched tool must not call the peer")
    });
    let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
    let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
    let other = ToolSpec::new(
        ToolId::new("other_tool", M0_REVISION).expect("tool id"),
        "other",
        r#"{"type":"object"}"#,
    )
    .expect("spec");
    let outcome = adapter.execute(&tool_call(&other), &tool_context(4096));
    assert_eq!(outcome.status(), ExecutionStatus::Denied);
    assert_eq!(outcome.effect(), EffectState::NotStarted);
    assert!(peer.calls().is_empty());
}

fn valid_config() -> Value {
    json!({
        "provider": {"id": "peer-provider", "model": "peer-model", "timeout_ms": 1500},
        "tools": {
            "backend": "peer-backend",
            "timeout_ms": 2000,
            "entries": [
                {
                    "id": "peer_read",
                    "description": "read through the peer",
                    "input_schema": {"type": "object", "properties": {}},
                    "access": "read",
                    "capability": "tool.invoke.v1",
                },
                {
                    "id": "peer_write",
                    "description": "write through the peer",
                    "input_schema": {"type": "object", "additionalProperties": false},
                    "access": "mutation",
                    "capability": "backend.execute.v1",
                },
                {
                    "id": "peer_exec",
                    "description": "execute through the peer",
                    "input_schema": {"type": "object"},
                    "access": "process",
                    "capability": "backend.execute.v1",
                }
            ]
        }
    })
}

#[test]
fn config_parses_closed_operator_schema_and_explicit_classifications() {
    let config = parse_config(&valid_config()).expect("valid config");
    let provider = config.provider.expect("provider");
    assert_eq!(provider.id, "peer-provider");
    assert_eq!(provider.model, "peer-model");
    assert_eq!(provider.timeout, Duration::from_millis(1500));
    let tools = config.tools.expect("tools");
    assert_eq!(tools.backend, "peer-backend");
    assert_eq!(tools.timeout, Duration::from_millis(2000));
    assert_eq!(tools.entries.len(), 3);
    assert_eq!(tools.entries[0].access, ToolAccess::Read);
    assert_eq!(tools.entries[0].capability.name(), TOOL_CAPABILITY);
    assert_eq!(tools.entries[1].access, ToolAccess::Mutation);
    assert_eq!(tools.entries[1].capability.name(), BACKEND_CAPABILITY);
    assert_eq!(tools.entries[2].access, ToolAccess::Process);
    assert_eq!(
        serde_json::from_str::<Value>(tools.entries[0].spec.input_schema_json())
            .expect("schema json"),
        json!({"type": "object", "properties": {}})
    );
    let empty = parse_config(&json!({})).expect("empty config");
    assert!(empty.provider.is_none() && empty.tools.is_none());
    assert!(
        parse_config(&json!({"provider": {"id": "p", "model": "m"}}))
            .expect("provider only")
            .tools
            .is_none()
    );
    let tools_only = json!({
        "tools": {
            "backend": "b",
            "entries": [{
                "id": "t",
                "description": "tool",
                "input_schema": {"type": "object"},
                "access": "read",
                "capability": "tool.invoke.v1",
            }]
        }
    });
    assert!(
        parse_config(&tools_only)
            .expect("tools only")
            .provider
            .is_none()
    );
}

#[test]
fn config_rejects_unknown_fields_bad_limits_and_unclassified_tools() {
    assert!(parse_config(&json!("not-an-object")).is_err());
    assert!(parse_config(&json!({"extra": true})).is_err());
    assert!(parse_config(&json!({"provider": {"id": "p", "model": "m", "extra": 1}})).is_err());
    assert!(parse_config(&json!({"provider": {"id": "@free", "model": "m"}})).is_err());
    assert!(
        parse_config(&json!({"provider": {"id": "p", "model": "m", "timeout_ms": 50}})).is_err()
    );
    assert!(
        parse_config(&json!({"provider": {"id": "p", "model": "m", "timeout_ms": 60_001}}))
            .is_err()
    );
    assert!(parse_config(&json!({"provider": {"id": "p"}})).is_err());
    assert!(parse_config(&json!({"tools": {"backend": "b", "entries": []}})).is_err());
    assert!(
        parse_config(&json!({"tools": {"backend": "bad label", "entries": [{
            "id": "t", "description": "d", "input_schema": {"type": "object"},
            "access": "read", "capability": "tool.invoke.v1"
        }]}}))
        .is_err()
    );
    let mut missing_access = valid_config();
    missing_access["tools"]["entries"][0]
        .as_object_mut()
        .expect("entry object")
        .remove("access");
    assert!(parse_config(&missing_access).is_err());
    let mut unknown_access = valid_config();
    unknown_access["tools"]["entries"][0]["access"] = json!("unknown");
    assert!(parse_config(&unknown_access).is_err());
    let mut bad_capability = valid_config();
    bad_capability["tools"]["entries"][0]["capability"] = json!("provider.stream.v1");
    assert!(parse_config(&bad_capability).is_err());
    let mut empty_schema = valid_config();
    empty_schema["tools"]["entries"][0]["input_schema"] = json!([]);
    assert!(parse_config(&empty_schema).is_err());
    let mut duplicate = valid_config();
    duplicate["tools"]["entries"][1]["id"] = json!("peer_read");
    assert!(parse_config(&duplicate).is_err());
    let mut entry_extra = valid_config();
    entry_extra["tools"]["entries"][0]["access_origin"] = json!("peer");
    assert!(parse_config(&entry_extra).is_err());
}
