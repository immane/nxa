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
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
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
    for case in ["unpolled", "malformed", "abandoned-permit", "expired"] {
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
        let deadline = if case == "expired" {
            Instant::now() - Duration::from_secs(1)
        } else {
            Instant::now() + Duration::from_secs(30)
        };
        let request = broker(host.clone()).request(&session, &call, ToolAccess::Process, deadline);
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
            OutcomeReason::Denied(match case {
                "malformed" => DenialReason::MalformedReply,
                "expired" => DenialReason::Expired,
                _ => DenialReason::Cancelled,
            })
        );
        assert_eq!(
            host.asks(),
            usize::from(matches!(case, "malformed" | "abandoned-permit"))
        );
        assert_eq!(host.withdrawals(), [DECISION_ID]);
    }
}

#[test]
fn human_only_and_insufficient_evidence_never_call_provider() {
    for (human_only, insufficient, expected) in [
        (true, false, DenialReason::HumanOnly),
        (false, true, DenialReason::InsufficientEvidence),
    ] {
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
        assert_eq!(
            host.records()[0].reason.code(),
            OutcomeReason::Denied(expected)
        );
        assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    }
}

#[test]
fn projection_cannot_substitute_the_admitted_subject_operation_or_provider() {
    let session = SessionId::new("session-1").unwrap();
    let call = approval_call();
    for (field, expected) in [
        ("initiator", DenialReason::ChangedAuthority),
        ("principal", DenialReason::ChangedAuthority),
        ("session", DenialReason::ChangedSession),
        ("operation", DenialReason::ChangedOperation),
        ("provider", DenialReason::ChangedProvider),
        ("dependency", DenialReason::ChangedDependencies),
    ] {
        let state = fresh_state(&session, &call);
        {
            let binding = &mut state.lock().unwrap().binding;
            match field {
                "initiator" => binding.initiator.installation = "other".into(),
                "principal" => binding.initiator.principal = "another-planner".into(),
                "session" => binding.session = "another-session".into(),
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
        let records = host.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].reason.code(), OutcomeReason::Denied(expected));
    }

    let dependencies = vec![
        DependencyBinding {
            kind: "policy".into(),
            id: "default".into(),
            revision: "r1".into(),
        },
        DependencyBinding {
            kind: "parent".into(),
            id: "grant-1".into(),
            revision: "r2".into(),
        },
    ];
    let state = fresh_state(&session, &call);
    state.lock().unwrap().binding.dependencies = dependencies.iter().rev().cloned().collect();
    let binding = decision_binding(&session, &call);
    let host = Arc::new(FakeHost::new(new_proposal(state), AskReply::Pending));
    let broker = Broker {
        host: host.clone(),
        initiator: binding.initiator,
        provider: binding.provider,
        operation: binding.operation,
        dependencies,
    };
    assert!(
        executor()
            .block_on(broker.request(
                &session,
                &call,
                ToolAccess::Process,
                Instant::now() + Duration::from_secs(1),
            ))
            .is_none()
    );
    assert_eq!(host.asks(), 0);
    let records = host.records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].reason.code(),
        OutcomeReason::Denied(DenialReason::ChangedDependencies)
    );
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
fn provider_allow_cannot_follow_a_changed_dispatch_target() {
    let session = SessionId::new("session-1").unwrap();
    let call = approval_call();
    for expected in [
        DenialReason::ChangedArguments,
        DenialReason::ChangedSession,
        DenialReason::ChangedAuthority,
        DenialReason::Disconnected,
    ] {
        let state = fresh_state(&session, &call);
        let host = Arc::new(FakeHost::new(
            new_proposal(state.clone()),
            AskReply::Ready {
                responder: provider(),
                bytes: ALLOW_JSON.to_vec(),
            },
        ));
        let permit = executor()
            .block_on(broker(host.clone()).request(
                &session,
                &call,
                ToolAccess::Process,
                Instant::now() + Duration::from_secs(30),
            ))
            .expect("valid answer before dispatch");
        {
            let mut live = state.lock().unwrap();
            match expected {
                DenialReason::ChangedArguments => {
                    live.binding.arguments_digest = normalized_arguments_digest(b"changed");
                }
                DenialReason::ChangedSession => live.binding.session = "session-2".into(),
                DenialReason::ChangedAuthority => live.binding.initiator.principal = "other".into(),
                DenialReason::Disconnected => live.disconnected = true,
                _ => unreachable!(),
            }
        }
        assert!(!permit());
        let records = host.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source, DecisionSource::Engine);
        assert_eq!(records[0].reason.code(), OutcomeReason::Denied(expected));
    }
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

#[test]
fn context_projection_requires_separate_read_access_before_asking() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let state = fresh_state(&session, &call);
    state.lock().expect("state lock").context_access_granted = false;
    let mut proposal = new_proposal(state);
    proposal.context = Some(ContextProjection::new("intent", vec![]).unwrap());
    let host = Arc::new(FakeHost::new(
        proposal,
        AskReply::Ready {
            responder: provider(),
            bytes: ALLOW_JSON.to_vec(),
        },
    ));
    assert!(
        executor()
            .block_on(broker(host.clone()).request(
                &session,
                &call,
                ToolAccess::Process,
                Instant::now() + Duration::from_secs(30),
            ))
            .is_none()
    );
    assert_eq!(host.asks(), 0);
    assert_eq!(host.records().len(), 1);
    assert_eq!(
        host.records()[0].reason.code(),
        OutcomeReason::Denied(DenialReason::ContextUnavailable)
    );
    assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
}

#[test]
fn pre_bind_hard_denial_flags_record_specific_safe_reasons() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let cases: [(&str, DenialReason); 7] = [
        ("cancelled", DenialReason::Cancelled),
        ("initiator_revoked", DenialReason::InitiatorRevoked),
        ("provider_revoked", DenialReason::ProviderRevoked),
        ("disconnected", DenialReason::Disconnected),
        ("budget_unavailable", DenialReason::BudgetUnavailable),
        ("not_delegated", DenialReason::NotDelegated),
        ("provider_unauthorized", DenialReason::ProviderUnauthorized),
    ];
    for (case, expected) in cases {
        let state = fresh_state(&session, &call);
        let mut proposal = new_proposal(state.clone());
        {
            let mut live = state.lock().expect("state lock");
            match case {
                "cancelled" => live.cancelled = true,
                "initiator_revoked" => live.initiator_revoked = true,
                "provider_revoked" => live.provider_revoked = true,
                "disconnected" => live.disconnected = true,
                "budget_unavailable" => live.budget_available = false,
                "not_delegated" => proposal.delegated = false,
                "provider_unauthorized" => live.binding.provider.designated = false,
                _ => unreachable!(),
            }
        }
        let host = Arc::new(FakeHost::new(
            proposal,
            AskReply::Ready {
                responder: provider(),
                bytes: ALLOW_JSON.to_vec(),
            },
        ));
        assert!(
            executor()
                .block_on(broker(host.clone()).request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_none(),
            "{case} must be denied"
        );
        assert_eq!(host.asks(), 0, "{case} must not prompt");
        let records = host.records();
        assert_eq!(records.len(), 1, "{case} must audit once");
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(expected),
            "{case} reason"
        );
        assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    }

    let state = fresh_state(&session, &call);
    let mut proposal = new_proposal(state);
    proposal.resources.clear();
    let host = Arc::new(FakeHost::new(proposal, AskReply::Pending));
    assert!(
        executor()
            .block_on(broker(host.clone()).request(
                &session,
                &call,
                ToolAccess::Process,
                Instant::now() + Duration::from_secs(30),
            ))
            .is_none()
    );
    assert_eq!(host.asks(), 0);
    let records = host.records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].reason.code(),
        OutcomeReason::Denied(DenialReason::InsufficientEvidence)
    );
}

#[test]
fn pending_context_read_requires_exact_provider_identity() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let state = fresh_state(&session, &call);
    let mut proposal = new_proposal(state);
    proposal.context =
        Some(ContextProjection::new("intent", vec!["evidence".into()]).expect("projection"));
    let host = Arc::new(FakeHost::new(proposal, AskReply::Pending));
    let broker = broker(host.clone());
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
        let read = host.read.lock().unwrap().clone().expect("pending read");
        let base = provider();
        let projection = read
            .read(&base, DECISION_ID, "ctx-1")
            .expect("authorized read");
        assert_eq!(projection.intent(), "intent");
        assert_eq!(projection.evidence().len(), 1);
        assert_eq!(projection.evidence()[0].as_str(), "evidence");

        let wrong_providers = [
            (
                "principal",
                ProviderBinding {
                    principal: "provider-2".into(),
                    ..base.clone()
                },
            ),
            (
                "installation",
                ProviderBinding {
                    installation: "install-other".into(),
                    ..base.clone()
                },
            ),
            (
                "connection",
                ProviderBinding {
                    connection: "conn-other".into(),
                    ..base.clone()
                },
            ),
            (
                "epoch",
                ProviderBinding {
                    epoch: base.epoch + 1,
                    ..base.clone()
                },
            ),
            (
                "grant_generation",
                ProviderBinding {
                    grant_generation: base.grant_generation + 1,
                    ..base.clone()
                },
            ),
            (
                "designated",
                ProviderBinding {
                    designated: false,
                    ..base.clone()
                },
            ),
            (
                "capability_granted",
                ProviderBinding {
                    capability_granted: false,
                    ..base.clone()
                },
            ),
        ];
        for (field, wrong) in wrong_providers {
            assert!(
                read.read(&wrong, DECISION_ID, "ctx-1").is_none(),
                "wrong {field} must be denied"
            );
        }
        assert!(read.read(&base, DECISION_ID, "ctx-2").is_none());
        assert!(read.read(&base, "decision-other", "ctx-1").is_none());
        assert!(read.read(&base, DECISION_ID, "ctx-1").is_some());
        drop(future);
        assert!(read.read(&base, DECISION_ID, "ctx-1").is_none());
    });
    assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    let records = host.records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].reason.code(),
        OutcomeReason::Denied(DenialReason::Cancelled)
    );
}

#[test]
fn pending_context_read_is_revoked_by_each_live_authority_flag() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let cases = [
        "context_access_granted",
        "initiator_revoked",
        "provider_revoked",
        "cancelled",
        "disconnected",
        "budget_available",
        "evidence",
        "binding",
    ];
    for case in cases {
        let state = fresh_state(&session, &call);
        let original = state.lock().expect("state lock").clone();
        let mut proposal = new_proposal(state.clone());
        proposal.context = Some(ContextProjection::new("intent", vec![]).unwrap());
        let host = Arc::new(FakeHost::new(proposal, AskReply::Pending));
        let broker = broker(host.clone());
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
            let read = host.read.lock().unwrap().clone().expect("pending read");
            assert!(
                read.read(&provider(), DECISION_ID, "ctx-1").is_some(),
                "{case} starts authorized"
            );
            {
                let mut live = state.lock().expect("state lock");
                match case {
                    "context_access_granted" => live.context_access_granted = false,
                    "initiator_revoked" => live.initiator_revoked = true,
                    "provider_revoked" => live.provider_revoked = true,
                    "cancelled" => live.cancelled = true,
                    "disconnected" => live.disconnected = true,
                    "budget_available" => live.budget_available = false,
                    "evidence" => live.evidence = EvidenceState::Insufficient,
                    "binding" => live.binding.call = "call-other".into(),
                    _ => unreachable!(),
                }
            }
            assert!(
                read.read(&provider(), DECISION_ID, "ctx-1").is_none(),
                "{case} must withdraw the pending read"
            );
            *state.lock().expect("state lock") = original.clone();
            assert!(
                read.read(&provider(), DECISION_ID, "ctx-1").is_none(),
                "{case} revocation must consume the reference"
            );
            drop(future);
        });
        assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
        let records = host.records();
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::Cancelled)
        );
    }
}

#[test]
fn pending_context_read_is_withdrawn_when_provider_denies() {
    let session = SessionId::new("session-1").expect("session");
    let call = approval_call();
    let state = fresh_state(&session, &call);
    let mut proposal = new_proposal(state);
    proposal.context = Some(ContextProjection::new("intent", vec![]).unwrap());
    let host = Arc::new(FakeHost::new(
        proposal,
        AskReply::Ready {
            responder: provider(),
            bytes: br#"{"id":"decision-appr-1","decision":"deny","reason":"not allowed"}"#.to_vec(),
        },
    ));
    let broker = broker(host.clone());
    let decision = broker.request(
        &session,
        &call,
        ToolAccess::Process,
        Instant::now() + Duration::from_secs(30),
    );
    assert!(executor().block_on(decision).is_none());
    let requests = host.requests.lock().expect("requests lock").clone();
    assert_eq!(requests[0].context_ref.as_deref(), Some("ctx-1"));
    let read = host
        .read
        .lock()
        .expect("read lock")
        .clone()
        .expect("read handle");
    assert!(read.read(&provider(), DECISION_ID, "ctx-1").is_none());
    assert_eq!(host.withdrawals(), vec![DECISION_ID.to_owned()]);
    let records = host.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].source, DecisionSource::Provider);
    assert_eq!(records[0].outcome, DecisionOutcome::Denied);
    assert_eq!(
        records[0].reason.code(),
        OutcomeReason::Denied(DenialReason::ProviderDenied)
    );
}
