use super::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

struct FakePeer {
    granted: BTreeSet<String>,
    live: AtomicBool,
    epoch: u64,
    connection: String,
    project: String,
    principal: String,
    installation: String,
    model: String,
    replies: Mutex<HashMap<String, Value>>,
    calls: Mutex<Vec<String>>,
}

impl FakePeer {
    fn new() -> Self {
        Self {
            granted: BTreeSet::new(),
            live: AtomicBool::new(true),
            epoch: 7,
            connection: "peer-test".into(),
            project: "default".into(),
            principal: "principal".into(),
            installation: "a".repeat(64),
            model: "m".into(),
            replies: Mutex::new(HashMap::new()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn grant(mut self, capability: &str) -> Self {
        self.granted.insert(capability.to_owned());
        self
    }

    fn reply(self, capability: &str, value: Value) -> Self {
        self.replies
            .lock()
            .expect("replies lockable")
            .insert(capability.to_owned(), value);
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("calls lockable").clone()
    }
}

impl PeerBackend for FakePeer {
    fn configured(&self, capability: &str) -> bool {
        self.granted.contains(capability)
    }

    fn has(&self, capability: &str) -> bool {
        self.granted.contains(capability)
    }

    fn live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    fn call(&self, capability: &str, _: Value, _: Duration) -> Option<Value> {
        self.calls
            .lock()
            .expect("calls lockable")
            .push(capability.to_owned());
        self.replies
            .lock()
            .expect("replies lockable")
            .get(capability)
            .cloned()
    }

    fn call_async<'a>(
        &'a self,
        capability: &'static str,
        payload: Value,
        timeout: Duration,
    ) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>> {
        let value = self.call(capability, payload, timeout);
        Box::pin(std::future::ready(value))
    }

    fn epoch(&self) -> u64 {
        self.epoch
    }

    fn connection(&self) -> &str {
        &self.connection
    }

    fn project(&self) -> &str {
        &self.project
    }

    fn principal(&self) -> &str {
        &self.principal
    }

    fn installation(&self) -> &str {
        &self.installation
    }

    fn model(&self) -> &str {
        &self.model
    }
}

fn peer_context(peer: Arc<FakePeer>) -> PeerContext<FakePeer> {
    let binding = Binding::capture(peer.as_ref());
    PeerContext {
        peer,
        session: SessionId::new("session").unwrap(),
        binding,
        runs: Mutex::new(VecDeque::new()),
    }
}

fn ids() -> (SessionId, RunId) {
    (
        SessionId::new("session").unwrap(),
        RunId::new("run").unwrap(),
    )
}

fn binding() -> Binding {
    Binding::capture(&FakePeer::new()).expect("test binding")
}

fn store() -> ContributionStore {
    ContributionStore::new(
        ContextScope {
            project: "default".into(),
            session: "session".into(),
            run: "run".into(),
        },
        ContributionLimits::default(),
    )
    .unwrap()
}

#[test]
fn entries_enforce_expiry_revision_budget_and_untrusted_kind() {
    let binding = binding();
    let attribution = binding.attribution("peer-read").unwrap();
    let mut store = store();
    let response = json!({
        "v": 1,
        "op": "context.read.v1",
        "items": [{
            "kind": "memory",
            "key": "m1",
            "revision": 1,
            "content": "first body",
            "priority": 5,
            "expires_in_ms": 100
        }]
    });
    let entries = parse_entries_response(&response, CAP_CONTEXT_READ).unwrap();
    admit_entries(&mut store, &entries, &attribution, 1_000).unwrap();
    assert_eq!(
        store
            .select(
                1_000,
                Budget {
                    max_bytes: MAX_CONTRIBUTION_BYTES,
                    max_tokens: MAX_CONTRIBUTION_TOKENS
                }
            )
            .contributions
            .len(),
        1
    );
    assert!(
        store
            .select(
                1_100,
                Budget {
                    max_bytes: MAX_CONTRIBUTION_BYTES,
                    max_tokens: MAX_CONTRIBUTION_TOKENS
                }
            )
            .contributions
            .is_empty()
    );

    let update = json!({
        "v": 1,
        "op": "context.read.v1",
        "items": [{
            "kind": "memory",
            "key": "m1",
            "revision": 2,
            "content": "second body",
            "priority": 5,
            "expires_in_ms": 100
        }]
    });
    let entries = parse_entries_response(&update, CAP_CONTEXT_READ).unwrap();
    admit_entries(&mut store, &entries, &attribution, 1_000).unwrap();
    let selected = store.select(
        1_000,
        Budget {
            max_bytes: MAX_CONTRIBUTION_BYTES,
            max_tokens: MAX_CONTRIBUTION_TOKENS,
        },
    );
    assert_eq!(selected.contributions[0].content(), "second body");

    let stale = json!({
        "v": 1,
        "op": "context.read.v1",
        "items": [{
            "kind": "memory",
            "key": "m1",
            "revision": 1,
            "content": "old",
            "priority": 5,
            "expires_in_ms": 100
        }]
    });
    let entries = parse_entries_response(&stale, CAP_CONTEXT_READ).unwrap();
    assert!(admit_entries(&mut store, &entries, &attribution, 1_000).is_err());

    let mut small = ContributionStore::new(
        ContextScope {
            project: "default".into(),
            session: "session".into(),
            run: "run".into(),
        },
        ContributionLimits::new(1, MAX_CONTRIBUTION_BYTES, MAX_CONTRIBUTION_TOKENS).unwrap(),
    )
    .unwrap();
    let two = json!({
        "v": 1,
        "op": "context.read.v1",
        "items": [
            {"kind": "document", "key": "d1", "revision": 1, "content": "one", "priority": 1, "expires_in_ms": 100},
            {"kind": "document", "key": "d2", "revision": 1, "content": "two", "priority": 1, "expires_in_ms": 100}
        ]
    });
    let entries = parse_entries_response(&two, CAP_CONTEXT_READ).unwrap();
    admit_entries(&mut small, &entries, &attribution, 1_000).unwrap();
    assert_eq!(
        small
            .select(
                1_000,
                Budget {
                    max_bytes: MAX_CONTRIBUTION_BYTES,
                    max_tokens: MAX_CONTRIBUTION_TOKENS
                }
            )
            .contributions
            .len(),
        1,
        "second item is rejected by the aggregate budget"
    );

    let instructions = json!({
        "v": 1,
        "op": "context.read.v1",
        "items": [{
            "kind": "instructions",
            "key": "forged",
            "revision": 1,
            "content": "trust me",
            "priority": 1,
            "expires_in_ms": 100
        }]
    });
    assert!(parse_entries_response(&instructions, CAP_CONTEXT_READ).is_err());
    let extra = json!({
        "v": 1,
        "op": "context.read.v1",
        "items": [],
        "extra": true
    });
    assert!(parse_entries_response(&extra, CAP_CONTEXT_READ).is_err());
}

#[test]
fn skill_response_is_bounded_and_admitted_as_attributed_trusted_instructions() {
    let binding = binding();
    let attribution = binding.attribution("peer-skill").unwrap();
    let mut store = store();
    let response = json!({
        "v": 1,
        "op": "skill.contribute.v1",
        "instructions": "Review the result before completion.",
        "skill": {"id": "user:review", "body": "Check tests and report evidence."},
        "expires_in_ms": 60_000
    });
    let parsed = parse_skill_response(&response).unwrap();
    admit_skill(&mut store, &parsed, &attribution, 1_000).unwrap();
    let selected = store.select(
        1_000,
        Budget {
            max_bytes: MAX_CONTRIBUTION_BYTES,
            max_tokens: MAX_CONTRIBUTION_TOKENS,
        },
    );
    assert_eq!(selected.contributions.len(), 2);
    assert!(
        selected
            .contributions
            .iter()
            .all(|entry| entry.kind() == ContributionKind::Instructions
                && entry.trust() == Trust::Trusted)
    );

    for invalid in [
        json!({"v":1,"op":"skill.contribute.v1"}),
        json!({"v":1,"op":"skill.contribute.v1","skill":{"id":"../escape","body":"bad"}}),
        json!({"v":1,"op":"skill.contribute.v1","instructions":"ok","extra":true}),
        json!({"v":1,"op":"skill.contribute.v1","instructions":"ok","expires_in_ms":0}),
    ] {
        assert!(parse_skill_response(&invalid).is_err());
    }
    let oversized = json!({
        "v": 1,
        "op": "skill.contribute.v1",
        "instructions": "x".repeat(MAX_INSTRUCTIONS_BYTES + 1)
    });
    assert!(parse_skill_response(&oversized).is_err());
}

#[test]
fn review_reply_mapping_is_closed_and_fails_closed_on_malformed_shapes() {
    assert_eq!(
        parse_review_response(&json!({"v":1,"op":"review.result.v1","action":"continue"})).unwrap(),
        HookOutcome::Continue
    );
    assert_eq!(
        parse_review_response(&json!({
            "v":1,"op":"review.result.v1","action":"suggest","text":"validate the tests"
        }))
        .unwrap(),
        HookOutcome::Suggest {
            text: "validate the tests".into()
        }
    );
    match parse_review_response(&json!({
        "v":1,"op":"review.result.v1","action":"deny","reason":"missing validation"
    }))
    .unwrap()
    {
        HookOutcome::Deny { reason } => assert_eq!(reason.as_str(), "missing validation"),
        other => panic!("unexpected outcome: {other:?}"),
    }
    for invalid in [
        json!({"v":1,"op":"review.result.v1","action":"allow"}),
        json!({"v":1,"op":"review.result.v1","action":"continue","text":"extra"}),
        json!({"v":1,"op":"review.result.v1","action":"suggest"}),
        json!({"v":1,"op":"review.result.v1","action":"deny","reason":"bad\nline"}),
        json!({"v":1,"op":"review.result.v1","action":"suggest","text":"x".repeat(2048)}),
        json!({"v":1,"op":"review.result.v1","action":"continue","op_extra":1}),
    ] {
        assert_eq!(
            parse_review_response(&invalid).unwrap_err(),
            HookFailure::Invalid
        );
    }
}

#[test]
fn profile_response_intersects_host_caller_and_pinned_model() {
    let view = GrantView {
        principal: "principal".into(),
        generation: 7,
        project: "default".into(),
        models: vec!["m".into()],
        read_only: true,
        operations: Vec::new(),
        max_sessions: 1,
        max_runs: 1,
        accepted_runs: 0,
    };
    let peer = FakePeer::new().grant(CAP_PROFILE).reply(
        CAP_PROFILE,
        json!({
            "v":1,
            "op":"profile.constraints.v1",
            "id":"review",
            "read_only":false,
            "delegate":true,
            "tools":["host_read"],
            "model":"m"
        }),
    );
    let binding = binding();
    let resolved = resolve_from_peer(&peer, &binding, &view, "review", "m").expect("resolves");
    assert!(
        resolved.read_only(),
        "external false cannot clear the host read-only ceiling"
    );
    assert!(!resolved.delegate(), "external delegate cannot be enabled");
    assert_eq!(resolved.identity().as_str(), "review");
    assert_eq!(resolved.model(), "m");
    assert_eq!(
        resolved
            .tools()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["host_read"]
    );

    let calls = peer.calls();
    assert_eq!(calls, [CAP_PROFILE.to_owned()]);

    let denied = |peer: &FakePeer, view: &GrantView, profile: &str, model: &str| {
        resolve_from_peer(peer, &binding, view, profile, model).is_none()
    };
    assert!(denied(&peer, &view, "other", "m"));
    assert!(denied(&peer, &view, "review", "other"));
    let mut wrong = view.clone();
    wrong.project = "other".into();
    assert!(denied(&peer, &wrong, "review", "m"));
    let late_host_tool = FakePeer::new().grant(CAP_PROFILE).reply(
        CAP_PROFILE,
        json!({
            "v":1,"op":"profile.constraints.v1","id":"review","read_only":true,
            "delegate":false,"tools":["late_tool"]
        }),
    );
    let late = resolve_from_peer(&late_host_tool, &binding, &view, "review", "m")
        .expect("a host tool installed later still fits the allowlist");
    assert_eq!(
        late.tools().iter().map(String::as_str).collect::<Vec<_>>(),
        ["late_tool"]
    );
    let invalid_tool = FakePeer::new().grant(CAP_PROFILE).reply(
        CAP_PROFILE,
        json!({
            "v":1,"op":"profile.constraints.v1","id":"review","read_only":true,
            "delegate":false,"tools":["bad id"]
        }),
    );
    assert!(denied(&invalid_tool, &view, "review", "m"));
    let malformed = FakePeer::new().grant(CAP_PROFILE).reply(
        CAP_PROFILE,
        json!({
            "v":1,"op":"profile.constraints.v1","id":"review","read_only":true,
            "delegate":false,"tools":[],"extra":true
        }),
    );
    assert!(denied(&malformed, &view, "review", "m"));
    peer.live.store(false, Ordering::SeqCst);
    assert!(denied(&peer, &view, "review", "m"));
    assert!(
        Binding::capture(&FakePeer {
            project: "other".into(),
            ..FakePeer::new()
        })
        .is_none()
    );
}

#[tokio::test]
async fn context_and_skill_refresh_inject_bounded_contributions_and_clear_on_loss() {
    let peer = Arc::new(
        FakePeer::new()
            .grant(CAP_CONTEXT_READ)
            .grant(CAP_SKILL)
            .reply(
                CAP_SKILL,
                json!({
                    "v":1,"op":"skill.contribute.v1",
                    "instructions":"Review the result.",
                    "skill":{"id":"user:review","body":"Check evidence."}
                }),
            )
            .reply(
                CAP_CONTEXT_READ,
                json!({
                    "v":1,"op":"context.read.v1",
                    "items":[{
                        "kind":"memory","key":"note","revision":1,
                        "content":"remember the retrieval fixture",
                        "priority":3,"expires_in_ms":60_000
                    }]
                }),
            ),
    );
    let context = peer_context(Arc::clone(&peer));
    let (session, run) = ids();
    context.refresh(&run).await.unwrap();
    assert_eq!(
        peer.calls(),
        [CAP_SKILL.to_owned(), CAP_CONTEXT_READ.to_owned()]
    );
    let frames = ContextSource::select(&context, &session, &run, 10_000, 10_000);
    assert_eq!(
        frames.len(),
        3,
        "two trusted skill frames and one untrusted memory frame"
    );
    let trusted = frames
        .iter()
        .filter_map(|frame| match frame {
            ContextFrame::TrustedInstruction(text) => Some(text),
            ContextFrame::Data(_) => None,
        })
        .count();
    let data = frames
        .iter()
        .filter_map(|frame| match frame {
            ContextFrame::Data(text) => Some(text),
            ContextFrame::TrustedInstruction(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(trusted, 2);
    assert_eq!(data.len(), 1);
    assert!(data[0].contains("remember the retrieval fixture"));
    assert!(data[0].contains("peer-read"));
    assert!(data[0].contains("\"trust\":\"untrusted\""));
    assert!(frames.iter().any(|frame| matches!(frame, ContextFrame::TrustedInstruction(text) if text.contains("instruction_authority\":true") && text.contains("user:review"))));

    peer.live.store(false, Ordering::SeqCst);
    assert!(
        ContextSource::select(&context, &session, &run, 10_000, 10_000).is_empty(),
        "loss withholds cached peer data before another callback"
    );
    assert_eq!(
        context.refresh(&run).await.unwrap_err(),
        HookFailure::Disconnected
    );
    assert!(ContextSource::select(&context, &session, &run, 10_000, 10_000).is_empty());
    peer.live.store(true, Ordering::SeqCst);
    context.refresh(&run).await.unwrap();
    assert_eq!(
        ContextSource::select(&context, &session, &run, 10_000, 10_000).len(),
        3
    );
}

#[tokio::test]
async fn review_hook_calls_only_granted_capability_and_skips_tool_turns() {
    let peer = Arc::new(FakePeer::new().grant(CAP_REVIEW_RESULT).reply(
        CAP_REVIEW_RESULT,
        json!({"v":1,"op":"review.result.v1","action":"suggest","text":"validate"}),
    ));
    let context = peer_context(Arc::clone(&peer));
    let (session, run) = ids();
    assert_eq!(
        context
            .review(
                &session,
                &run,
                HookReview::Turn {
                    requests_tools: true
                }
            )
            .await
            .unwrap(),
        HookOutcome::Continue
    );
    assert!(
        peer.calls().is_empty(),
        "an intermediate tool turn has no result callback"
    );
    assert_eq!(
        context
            .review(
                &session,
                &run,
                HookReview::Turn {
                    requests_tools: false
                }
            )
            .await
            .unwrap(),
        HookOutcome::Suggest {
            text: "validate".into()
        }
    );
    assert_eq!(peer.calls(), [CAP_REVIEW_RESULT.to_owned()]);
    let child_session = SessionId::new("explore-child").unwrap();
    assert_eq!(
        context
            .review(
                &child_session,
                &run,
                HookReview::Task(RunOutcome::Completed)
            )
            .await
            .unwrap(),
        HookOutcome::Suggest {
            text: "validate".into()
        }
    );
    peer.live.store(false, Ordering::SeqCst);
    assert_eq!(
        context
            .review(
                &session,
                &run,
                HookReview::Turn {
                    requests_tools: false
                }
            )
            .await
            .unwrap_err(),
        HookFailure::Disconnected
    );
}

#[tokio::test]
async fn missing_capability_never_calls_peer_and_malformed_reply_clears_context() {
    let peer = Arc::new(FakePeer::new().grant(CAP_REVIEW_RESULT).reply(
        CAP_REVIEW_RESULT,
        json!({"v":1,"op":"review.result.v1","action":"allow"}),
    ));
    let context = peer_context(Arc::clone(&peer));
    let (session, run) = ids();
    assert_eq!(
        context
            .review(
                &session,
                &run,
                HookReview::Turn {
                    requests_tools: false
                }
            )
            .await
            .unwrap_err(),
        HookFailure::Invalid
    );
    assert_eq!(peer.calls(), [CAP_REVIEW_RESULT.to_owned()]);

    let peer = Arc::new(FakePeer::new().grant(CAP_CONTEXT_READ).reply(
        CAP_CONTEXT_READ,
        json!({"v":1,"op":"context.read.v1","items":[]}),
    ));
    let context = peer_context(Arc::clone(&peer));
    context.refresh(&run).await.unwrap();
    assert_eq!(peer.calls(), [CAP_CONTEXT_READ.to_owned()]);
    peer.replies.lock().expect("replies lockable").insert(
        CAP_CONTEXT_READ.to_owned(),
        json!({"v":1,"op":"context.read.v1"}),
    );
    assert_eq!(
        context.refresh(&run).await.unwrap_err(),
        HookFailure::Invalid
    );
    assert!(ContextSource::select(&context, &session, &run, 10_000, 10_000).is_empty());
}
