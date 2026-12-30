use super::*;
use nxa_core::{
    ApprovalBinding, ApprovalId, ApprovedScope, CallId, M0_REVISION, NormalizedArgs, RunId,
    SessionId, ToolAccess, ToolId,
};
use nxa_extensions::decision::{
    AuthorityContext, CurrentState, DecisionBinding, DecisionOutcome, DecisionRecord,
    DecisionRequest, DecisionSource, DenialReason, EvidenceState, OutcomeReason, ProviderBinding,
    normalized_arguments_digest,
};
use nxa_runtime::runtime::DecisionProvider;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const DECISION_ID: &str = "decision-appr-1";
const ALLOW_JSON: &[u8] =
    br#"{"id":"decision-appr-1","decision":"allow","reason":"approved after review"}"#;

enum AskReply {
    Ready {
        responder: ProviderBinding,
        bytes: Vec<u8>,
    },
    Pending,
}

struct FakeHost {
    read: Mutex<Option<DecisionRead>>,
    proposal: Mutex<Option<Proposal>>,
    ask_reply: Mutex<Option<AskReply>>,
    asks: AtomicUsize,
    records: Mutex<Vec<DecisionRecord>>,
    withdrawals: Mutex<Vec<String>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl FakeHost {
    fn new(proposal: Proposal, ask_reply: AskReply) -> Self {
        Self {
            read: Mutex::new(None),
            proposal: Mutex::new(Some(proposal)),
            ask_reply: Mutex::new(Some(ask_reply)),
            asks: AtomicUsize::new(0),
            records: Mutex::new(Vec::new()),
            withdrawals: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn asks(&self) -> usize {
        self.asks.load(Ordering::SeqCst)
    }

    fn records(&self) -> Vec<DecisionRecord> {
        self.records.lock().expect("records lock").clone()
    }

    fn withdrawals(&self) -> Vec<String> {
        self.withdrawals.lock().expect("withdrawals lock").clone()
    }
}

impl DecisionHost for FakeHost {
    fn project(
        &self,
        _id: &str,
        _session: &SessionId,
        _call: &ApprovalBinding,
    ) -> Option<Proposal> {
        self.proposal.lock().expect("proposal lock").take()
    }

    fn ask(
        &self,
        _provider: &ProviderBinding,
        request: &DecisionRequest,
        context: Option<DecisionRead>,
    ) -> Answer {
        *self.read.lock().unwrap() = context;
        self.asks.fetch_add(1, Ordering::SeqCst);
        self.requests
            .lock()
            .expect("requests lock")
            .push(request.clone());
        let reply = self.ask_reply.lock().expect("ask reply lock").take();
        Box::pin(async move {
            match reply {
                Some(AskReply::Ready { responder, bytes }) => Some((responder, bytes)),
                Some(AskReply::Pending) => {
                    std::future::pending::<Option<(ProviderBinding, Vec<u8>)>>().await
                }
                None => None,
            }
        })
    }

    fn record(&self, record: DecisionRecord) {
        self.records.lock().expect("records lock").push(record);
    }

    fn withdraw(&self, id: &str) {
        self.withdrawals
            .lock()
            .expect("withdrawals lock")
            .push(id.to_owned());
    }
}

fn approval_call() -> ApprovalBinding {
    ApprovalBinding::new(
        ApprovalId::new("appr-1").expect("approval id"),
        RunId::new("run-1").expect("run id"),
        CallId::new("call-1").expect("call id"),
        ToolId::new("host_exec", M0_REVISION).expect("tool id"),
        NormalizedArgs::new(r#"{"argv":["true"]}"#).expect("arguments"),
        ApprovedScope::new("project-read").expect("scope"),
        Duration::from_secs(120),
        7,
    )
}

fn provider() -> ProviderBinding {
    ProviderBinding {
        principal: "provider-1".into(),
        installation: "install-2".into(),
        connection: "conn-2".into(),
        epoch: 2,
        grant_generation: 5,
        designated: true,
        capability_granted: true,
    }
}

fn decision_binding(session: &SessionId, call: &ApprovalBinding) -> DecisionBinding {
    DecisionBinding {
        initiator: AuthorityContext {
            principal: "principal-1".into(),
            installation: "install-1".into(),
            connection: "conn-1".into(),
            epoch: 1,
            grant_generation: 4,
            project: "project-1".into(),
            budget_owner: "owner-1".into(),
        },
        provider: provider(),
        session: session.as_str().into(),
        run: call.run().as_str().into(),
        call: call.call().as_str().into(),
        tool: call.tool().name().into(),
        tool_revision: call.tool().revision().to_string(),
        arguments_digest: normalized_arguments_digest(call.args().as_str().as_bytes()),
        scope: call.scope().as_str().into(),
        policy_revision: u64::from(call.policy_revision()),
        operation: "tool.execute".into(),
        dependencies: Vec::new(),
    }
}

fn new_proposal(state: Arc<Mutex<CurrentState>>) -> Proposal {
    Proposal {
        state,
        human_only: false,
        delegated: true,
        preview: "Run tests".into(),
        resources: vec!["workspace-1".into()],
        context: None,
        deadline: Instant::now() + Duration::from_secs(30),
    }
}

fn fresh_state(session: &SessionId, call: &ApprovalBinding) -> Arc<Mutex<CurrentState>> {
    Arc::new(Mutex::new(CurrentState {
        binding: decision_binding(session, call),
        initiator_revoked: false,
        provider_revoked: false,
        cancelled: false,
        disconnected: false,
        evidence: EvidenceState::Sufficient,
        context_access_granted: true,
        budget_available: true,
    }))
}

fn broker(host: Arc<FakeHost>) -> Broker {
    let binding = decision_binding(&SessionId::new("session-1").unwrap(), &approval_call());
    Broker {
        host,
        initiator: binding.initiator,
        provider: binding.provider,
        operation: binding.operation,
        dependencies: binding.dependencies,
    }
}

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("test runtime builds")
}

fn poll_once(future: &mut DecisionFuture) -> std::task::Poll<Option<DispatchPermit>> {
    struct NoopWake;
    impl std::task::Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }
    let waker = std::task::Waker::from(Arc::new(NoopWake));
    let mut context = std::task::Context::from_waker(&waker);
    std::future::Future::poll(future.as_mut(), &mut context)
}

#[test]
fn successful_allow_uses_candidate_reply_json_and_records_provider_allow() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let state = fresh_state(&session, &call);
    let host = Arc::new(FakeHost::new(
        new_proposal(state.clone()),
        AskReply::Ready {
            responder: provider(),
            bytes: ALLOW_JSON.to_vec(),
        },
    ));
    let broker = broker(host.clone());
    let permit = executor()
        .block_on(broker.request(
            &session,
            &call,
            ToolAccess::Process,
            Instant::now() + Duration::from_secs(30),
        ))
        .expect("provider allow yields a permit");
    assert_eq!(host.asks(), 1);
    assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    let requests = host.requests.lock().expect("requests lock").clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].id, DECISION_ID);
    assert_eq!(requests[0].tool, "host_exec");
    assert!(host.records().is_empty());
    assert!(permit());
    let records = host.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].decision_id, DECISION_ID);
    assert_eq!(records[0].source, DecisionSource::Provider);
    assert_eq!(records[0].outcome, DecisionOutcome::Allowed);
    assert_eq!(records[0].reason.code(), OutcomeReason::AllowedProvider);
    assert_eq!(records[0].reason.detail(), Some("approved after review"));
}

#[test]
fn abandoned_decisions_and_malformed_replies_are_audited_once() {
    let session = SessionId::new("session-1").unwrap();
    let call = approval_call();
    for case in ["unpolled", "malformed", "abandoned-permit"] {
        let host = Arc::new(FakeHost::new(
            new_proposal(fresh_state(&session, &call)),
            AskReply::Ready {
                responder: provider(),
                bytes: if case == "malformed" {
                    b"{}".to_vec()
                } else {
                    ALLOW_JSON.to_vec()
                },
            },
        ));
        let request = broker(host.clone()).request(
            &session,
            &call,
            ToolAccess::Process,
            Instant::now() + Duration::from_secs(30),
        );
        if case == "unpolled" {
            drop(request);
        } else {
            let permit = executor().block_on(request);
            assert_eq!(permit.is_some(), case == "abandoned-permit");
            drop(permit);
        }
        let records = host.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source, DecisionSource::Engine);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(if case == "malformed" {
                DenialReason::MalformedReply
            } else {
                DenialReason::Cancelled
            })
        );
        assert_eq!(host.withdrawals(), [DECISION_ID]);
    }
}

#[test]
fn human_only_and_insufficient_evidence_never_call_provider() {
    for (human_only, insufficient) in [(true, false), (false, true)] {
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        let state = fresh_state(&session, &call);
        if insufficient {
            state.lock().expect("state lock").evidence = EvidenceState::Insufficient;
        }
        let mut proposal = new_proposal(state.clone());
        proposal.human_only = human_only;
        let host = Arc::new(FakeHost::new(
            proposal,
            AskReply::Ready {
                responder: provider(),
                bytes: ALLOW_JSON.to_vec(),
            },
        ));
        let broker = broker(host.clone());
        let reply = executor().block_on(broker.request(
            &session,
            &call,
            ToolAccess::Process,
            Instant::now() + Duration::from_secs(30),
        ));
        assert!(reply.is_none());
        assert_eq!(host.asks(), 0);
        assert_eq!(host.records().len(), 1);
        assert_eq!(host.records()[0].outcome, DecisionOutcome::Denied);
        assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    }
}

#[test]
fn projection_cannot_substitute_the_admitted_subject_operation_or_provider() {
    let session = SessionId::new("session-1").unwrap();
    let call = approval_call();
    for field in ["initiator", "operation", "provider", "dependency"] {
        let state = fresh_state(&session, &call);
        {
            let binding = &mut state.lock().unwrap().binding;
            match field {
                "initiator" => binding.initiator.installation = "other".into(),
                "operation" => binding.operation = "another".into(),
                "provider" => binding.provider.epoch += 1,
                _ => binding.dependencies.push(DependencyBinding {
                    kind: "tool".into(),
                    id: "replacement".into(),
                    revision: "1".into(),
                }),
            }
        }
        let host = Arc::new(FakeHost::new(new_proposal(state), AskReply::Pending));
        let decision = broker(host.clone()).request(
            &session,
            &call,
            ToolAccess::Process,
            Instant::now() + Duration::from_secs(1),
        );
        assert!(executor().block_on(decision).is_none());
        assert_eq!(host.asks(), 0);
    }
}

#[test]
fn wrong_responder_records_only_engine_denial() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let state = fresh_state(&session, &call);
    let wrong = ProviderBinding {
        principal: "provider-2".into(),
        ..provider()
    };
    let host = Arc::new(FakeHost::new(
        new_proposal(state),
        AskReply::Ready {
            responder: wrong,
            bytes: ALLOW_JSON.to_vec(),
        },
    ));
    let broker = broker(host.clone());
    let reply = executor().block_on(broker.request(
        &session,
        &call,
        ToolAccess::Process,
        Instant::now() + Duration::from_secs(30),
    ));
    assert!(reply.is_none());
    assert_eq!(host.asks(), 1);
    assert_eq!(host.records().len(), 1);
    assert_eq!(
        host.records()[0].reason.code(),
        OutcomeReason::Denied(DenialReason::ChangedProvider)
    );
    assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
}

#[test]
fn initiator_revocation_between_answer_and_consumption_denies_while_provider_valid() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let state = fresh_state(&session, &call);
    let host = Arc::new(FakeHost::new(
        new_proposal(state.clone()),
        AskReply::Ready {
            responder: provider(),
            bytes: ALLOW_JSON.to_vec(),
        },
    ));
    let broker = broker(host.clone());
    let permit = executor()
        .block_on(broker.request(
            &session,
            &call,
            ToolAccess::Process,
            Instant::now() + Duration::from_secs(30),
        ))
        .expect("permit before revocation");
    {
        let mut current = state.lock().expect("state lock");
        current.initiator_revoked = true;
        assert!(!current.provider_revoked);
        assert!(current.binding.provider.is_authorized());
    }
    assert!(!permit());
    let records = host.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, DecisionOutcome::Denied);
    assert_eq!(records[0].source, DecisionSource::Engine);
    assert_eq!(
        records[0].reason.code(),
        OutcomeReason::Denied(DenialReason::InitiatorRevoked)
    );
}

#[test]
fn context_withdrawal_denies_permit_and_dropped_pending_future_withdraws() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let state = fresh_state(&session, &call);
    let mut proposal = new_proposal(state.clone());
    proposal.context = Some(ContextProjection::new("intent", vec![]).unwrap());
    let host = Arc::new(FakeHost::new(
        proposal,
        AskReply::Ready {
            responder: provider(),
            bytes: ALLOW_JSON.to_vec(),
        },
    ));
    let broker = broker(host.clone());
    let permit = executor()
        .block_on(broker.request(
            &session,
            &call,
            ToolAccess::Process,
            Instant::now() + Duration::from_secs(30),
        ))
        .expect("context-bound permit");
    let requests = host.requests.lock().expect("requests lock").clone();
    assert_eq!(requests[0].context_ref.as_deref(), Some("ctx-1"));
    assert!(
        host.read
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .read(&provider(), DECISION_ID, "ctx-1")
            .is_none()
    );
    assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    state.lock().expect("state lock").context_access_granted = false;
    assert!(!permit());
    let records = host.records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].reason.code(),
        OutcomeReason::Denied(DenialReason::ContextUnavailable)
    );

    let state = fresh_state(&session, &call);
    let mut proposal = new_proposal(state);
    proposal.context = Some(ContextProjection::new("intent", vec![]).unwrap());
    let host = Arc::new(FakeHost::new(proposal, AskReply::Pending));
    let broker = self::broker(host.clone());
    let runtime = executor();
    runtime.block_on(async {
        let mut future = broker.request(
            &session,
            &call,
            ToolAccess::Process,
            Instant::now() + Duration::from_secs(30),
        );
        assert!(matches!(poll_once(&mut future), std::task::Poll::Pending));
        assert_eq!(host.asks(), 1);
        let read = host.read.lock().unwrap().clone().unwrap();
        let mut other = provider();
        other.epoch += 1;
        assert!(read.read(&other, DECISION_ID, "ctx-1").is_none());
        assert!(read.read(&provider(), "wrong", "ctx-1").is_none());
        assert!(read.read(&provider(), DECISION_ID, "ctx-1").is_some());
        drop(future);
        assert!(read.read(&provider(), DECISION_ID, "ctx-1").is_none());
    });
    assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    assert_eq!(host.records().len(), 1);
    assert_eq!(
        host.records()[0].reason.code(),
        OutcomeReason::Denied(DenialReason::Cancelled)
    );
}
