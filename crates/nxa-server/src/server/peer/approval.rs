//! Delegated pre-dispatch decision callback for a dedicated peer binding.
//!
//! Installed by [`compose`] when the operator-selected peer is configured with
//! `approval.decision.v1`. A revoked binding keeps the fail-closed adapter
//! installed and never falls back to a human prompt. The adapter implements the Candidate 3
//! external decision route from `docs/contracts/08-peer-negotiation.md`: it
//! binds one pending call, asks the designated peer through the private
//! transport, and consumes an allow at most once at dispatch. Loss, timeout,
//! revocation, malformed or mismatched replies deny without a human prompt or
//! a weaker fallback.

use crate::logging;
use nxa_core::{ApprovalBinding, SessionId, ToolAccess};
use nxa_extensions::decision::{
    ApprovalPolicy, AuthorityContext, CAPABILITY_DECISION, CurrentState, DecisionBinding,
    DecisionEffect, DecisionOutcome, DecisionRecord, DecisionReply, DecisionRequest,
    DecisionSource, DecisionValue, DenialReason, EvidenceState, MAX_PREVIEW_CHARS, MAX_RESOURCES,
    MAX_TIMEOUT_MS, PendingDecision, PendingDecisionSpec, PolicyFacts, PolicyRoute,
    ProviderBinding, ToolAction, normalized_arguments_digest, route_policy,
};
use nxa_runtime::Runtime;
use nxa_runtime::runtime::{DecisionFuture, DecisionProvider, DispatchCheck};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

const OPERATION: &str = "tool.execute";
const INITIATOR_PRINCIPAL: &str = "operator";
const INITIATOR_INSTALLATION: &str = "local";
const INITIATOR_CONNECTION: &str = "server";
const INITIATOR_EPOCH: u64 = 1;
const INITIATOR_GENERATION: u64 = 1;
const INITIATOR_BUDGET_OWNER: &str = "operator";

type Recorder = Arc<dyn Fn(DecisionRecord) + Send + Sync>;

/// Narrow view of the private peer channel used by this adapter. The concrete
/// `Peer` owns framing, authentication and callback cancellation.
trait Endpoint: Send + Sync {
    fn has(&self, capability: &str) -> bool;
    fn live(&self) -> bool;
    fn epoch(&self) -> u64;
    fn connection(&self) -> &str;
    fn principal(&self) -> &str;
    fn installation(&self) -> &str;
    fn project(&self) -> &str;
    fn call_async<'a>(
        &'a self,
        op: &'a str,
        body: Value,
        timeout: Duration,
    ) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>>;
}

impl Endpoint for super::Peer {
    fn has(&self, capability: &str) -> bool {
        super::Peer::has(self, capability)
    }

    fn live(&self) -> bool {
        super::Peer::live(self)
    }

    fn epoch(&self) -> u64 {
        super::Peer::epoch(self)
    }

    fn connection(&self) -> &str {
        super::Peer::connection(self)
    }

    fn principal(&self) -> &str {
        super::Peer::principal(self)
    }

    fn installation(&self) -> &str {
        super::Peer::installation(self)
    }

    fn project(&self) -> &str {
        super::Peer::project(self)
    }

    fn call_async<'a>(
        &'a self,
        op: &'a str,
        body: Value,
        timeout: Duration,
    ) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>> {
        Box::pin(async move { super::Peer::call_async(self, op, body, timeout).await })
    }
}

/// Installs the delegated decision provider on one dedicated session runtime.
/// Without a launch-configured `approval.decision.v1` grant the runtime is
/// unchanged; the dedicated launcher only calls this for an approval-role
/// binding. Revocation keeps the provider installed so resolution still
/// denies closed rather than falling back to ordinary manual approval.
pub(super) fn compose(runtime: Runtime, peer: Arc<super::Peer>) -> Runtime {
    if !peer.configured(CAPABILITY_DECISION) {
        return runtime;
    }
    let record: Recorder = Arc::new(log_record);
    runtime.with_decision_provider(Arc::new(Decisions::new(peer, record)))
}

struct Decisions {
    peer: Arc<dyn Endpoint>,
    record: Recorder,
}

impl Decisions {
    fn new(peer: Arc<dyn Endpoint>, record: Recorder) -> Self {
        Self { peer, record }
    }
}

fn log_record(record: DecisionRecord) {
    let source = match record.source {
        DecisionSource::Policy => "policy",
        DecisionSource::Operator => "operator",
        DecisionSource::Provider => "provider",
        DecisionSource::Engine => "engine",
    };
    let outcome = match record.outcome {
        DecisionOutcome::Allowed => "allowed",
        DecisionOutcome::Denied => "denied",
    };
    logging::event(
        "peer.decision",
        format_args!(
            "decision_id={} source={} outcome={} reason={} detail={}",
            record.decision_id,
            source,
            outcome,
            record.reason.code().as_str(),
            record.reason.detail().unwrap_or("-")
        ),
    );
}

struct Audit {
    record: Recorder,
    id: String,
    pending: Option<DenialReason>,
}

impl Audit {
    fn deny(mut self, reason: DenialReason) -> Option<DispatchCheck> {
        self.pending = Some(reason);
        None
    }

    fn finish(mut self, record: DecisionRecord) {
        self.pending = None;
        (self.record)(record);
    }
}

impl Drop for Audit {
    fn drop(&mut self) {
        if let Some(reason) = self.pending.take() {
            (self.record)(DecisionRecord::denied(
                &self.id,
                DecisionSource::Engine,
                reason,
            ));
        }
    }
}

fn action_for(access: ToolAccess) -> (ToolAction, DecisionEffect) {
    match access {
        ToolAccess::Read => (ToolAction::Read, DecisionEffect::Read),
        ToolAccess::Mutation => (ToolAction::Mutate, DecisionEffect::Write),
        ToolAccess::Process => (ToolAction::Execute, DecisionEffect::Process),
        ToolAccess::Unknown => (ToolAction::Unknown, DecisionEffect::Unknown),
    }
}

/// Unclassified tools and background execution scopes are human-only. The
/// runtime never routes a manual operator gate here, and an exact single-use
/// delegated allow never creates a reusable session or run grant.
fn is_human_only(call: &ApprovalBinding, access: ToolAccess) -> bool {
    matches!(access, ToolAccess::Unknown) || call.scope().as_str().starts_with("exec:background")
}

/// Builds the bounded display text without echoing raw normalized arguments.
/// The exact action, scope and arguments remain bound internally; this text is
/// untrusted display material and never authorizes dispatch.
fn preview(call: &ApprovalBinding) -> Option<String> {
    // A command scope can include a secret in a different word from its
    // option name. Never forward any part of the free-form command.
    let scope = if call.scope().as_str().contains(['/', '\\']) {
        "[path] [redacted]"
    } else {
        "[redacted]"
    };
    let rendered = format!("tool {} scope {}", call.tool().name(), scope);
    (rendered.chars().count() <= MAX_PREVIEW_CHARS).then_some(rendered)
}

/// One opaque resource ID derived from the exact approved scope. It does not
/// disclose paths or command text and stays inside the closed ID vocabulary.
fn resources(call: &ApprovalBinding) -> Vec<String> {
    let scope = call.scope().as_str();
    if scope.is_empty() {
        return vec![format!("tool-{}", call.tool().name())];
    }
    let digest = normalized_arguments_digest(scope.as_bytes());
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut id = String::with_capacity(38);
    id.push_str("scope-");
    for byte in digest.iter().take(16).copied() {
        id.push(char::from(HEX[usize::from(byte >> 4)]));
        id.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    vec![id]
}

fn provider_binding(peer: &dyn Endpoint) -> ProviderBinding {
    let epoch = peer.epoch();
    ProviderBinding {
        principal: peer.principal().to_owned(),
        installation: peer.installation().to_owned(),
        connection: peer.connection().to_owned(),
        epoch,
        grant_generation: epoch,
        designated: true,
        capability_granted: peer.has(CAPABILITY_DECISION),
    }
}

/// The dedicated server is the local operator initiator; the peer is the
/// separately bound decision provider. Project comes from the peer binding
/// and is rebound on every check.
fn decision_binding(
    peer: &dyn Endpoint,
    session: &SessionId,
    call: &ApprovalBinding,
) -> DecisionBinding {
    DecisionBinding {
        initiator: AuthorityContext {
            principal: INITIATOR_PRINCIPAL.into(),
            installation: INITIATOR_INSTALLATION.into(),
            connection: INITIATOR_CONNECTION.into(),
            epoch: INITIATOR_EPOCH,
            grant_generation: INITIATOR_GENERATION,
            project: peer.project().to_owned(),
            budget_owner: INITIATOR_BUDGET_OWNER.into(),
        },
        provider: provider_binding(peer),
        session: session.as_str().to_owned(),
        run: call.run().as_str().to_owned(),
        call: call.call().as_str().to_owned(),
        tool: call.tool().name().to_owned(),
        tool_revision: call.tool().revision().to_string(),
        arguments_digest: normalized_arguments_digest(call.args().as_str().as_bytes()),
        scope: call.scope().as_str().to_owned(),
        policy_revision: u64::from(call.policy_revision()),
        operation: OPERATION.into(),
        dependencies: Vec::new(),
    }
}

fn current_state(peer: &dyn Endpoint, session: &SessionId, call: &ApprovalBinding) -> CurrentState {
    CurrentState {
        binding: decision_binding(peer, session, call),
        initiator_revoked: false,
        provider_revoked: !peer.has(CAPABILITY_DECISION),
        cancelled: false,
        disconnected: !peer.live(),
        evidence: EvidenceState::Sufficient,
        context_access_granted: false,
        budget_available: true,
    }
}

fn elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

impl DecisionProvider for Decisions {
    fn request(
        &self,
        session: &SessionId,
        call: &ApprovalBinding,
        access: ToolAccess,
        deadline: Instant,
    ) -> DecisionFuture {
        nxa_runtime::runtime::immediate_decision(
            self.request_for_dispatch(session, call, access, deadline),
        )
    }

    fn request_for_dispatch(
        &self,
        session: &SessionId,
        call: &ApprovalBinding,
        access: ToolAccess,
        deadline: Instant,
    ) -> DecisionFuture<DispatchCheck> {
        let peer = self.peer.clone();
        let record = self.record.clone();
        let session = session.clone();
        let call = call.clone();
        let id = format!("decision-{}", call.approval().as_str());
        let mut audit = Audit {
            record,
            id: id.clone(),
            pending: Some(DenialReason::Cancelled),
        };
        Box::pin(async move {
            let start = Instant::now();
            audit.pending = Some(DenialReason::InvalidRequest);
            let provider = provider_binding(peer.as_ref());
            let has_grant = peer.has(CAPABILITY_DECISION);
            let (tool_action, effect) = action_for(access);
            let route = route_policy(&PolicyFacts {
                hard_denied: false,
                read_only: false,
                action: tool_action,
                approval_required: true,
                approval_policy: ApprovalPolicy::External,
                operator_available: false,
                human_only: is_human_only(&call, access),
                externally_delegated: has_grant,
                provider: provider.readiness(peer.live()),
            });
            match route {
                PolicyRoute::AskDecisionProvider => {}
                PolicyRoute::Deny(reason) => {
                    return audit.deny(reason);
                }
                PolicyRoute::Proceed | PolicyRoute::AskOperator => {
                    return audit.deny(DenialReason::HardDenied);
                }
            }
            let Some(preview) = preview(&call) else {
                return audit.deny(DenialReason::InsufficientEvidence);
            };
            let resources = resources(&call);
            if resources.is_empty() || resources.len() > MAX_RESOURCES {
                return audit.deny(DenialReason::InsufficientEvidence);
            }
            let deadline_ms = deadline
                .saturating_duration_since(start)
                .as_millis()
                .min(u128::from(MAX_TIMEOUT_MS).min(5000)) as u64;
            if deadline_ms == 0 {
                return audit.deny(DenialReason::Expired);
            }
            let binding = decision_binding(peer.as_ref(), &session, &call);
            let effects = if effect == DecisionEffect::Unknown {
                vec![DecisionEffect::Unknown]
            } else {
                vec![effect, DecisionEffect::Unknown]
            };
            let request = DecisionRequest {
                id: id.clone(),
                tool: call.tool().name().to_owned(),
                action: tool_action,
                resources,
                effects,
                context_ref: None,
                preview,
                timeout_ms: deadline_ms,
            };
            let mut pending = match PendingDecision::bind(
                PendingDecisionSpec {
                    request,
                    binding,
                    deadline_ms,
                    evidence: EvidenceState::Sufficient,
                    context_access_granted: false,
                },
                0,
            ) {
                Ok(pending) => pending,
                Err(error) => {
                    return audit.deny(error.denial_reason());
                }
            };
            let Some(timeout_ms) = pending.remaining_timeout_ms(elapsed_ms(start)) else {
                return audit.deny(DenialReason::Expired);
            };
            let mut outgoing = pending.request().clone();
            outgoing.timeout_ms = timeout_ms;
            let until = start + Duration::from_millis(deadline_ms);
            let wait = Duration::from_millis(timeout_ms);
            audit.pending = Some(DenialReason::Cancelled);
            let answer = tokio::time::timeout(
                wait,
                peer.call_async(CAPABILITY_DECISION, outgoing.to_json(), wait),
            )
            .await;
            let value = match answer {
                Ok(Some(value)) => value,
                Ok(None) => {
                    return audit.deny(if !peer.has(CAPABILITY_DECISION) {
                        DenialReason::ProviderRevoked
                    } else if Instant::now() >= until {
                        DenialReason::Expired
                    } else {
                        DenialReason::Disconnected
                    });
                }
                Err(_) => {
                    return audit.deny(DenialReason::Expired);
                }
            };
            if Instant::now() >= until {
                return audit.deny(DenialReason::Expired);
            }
            if !peer.has(CAPABILITY_DECISION) {
                return audit.deny(DenialReason::ProviderRevoked);
            }
            if !peer.live() {
                return audit.deny(DenialReason::Disconnected);
            }
            audit.pending = Some(DenialReason::MalformedReply);
            let Ok(bytes) = serde_json::to_vec(&value) else {
                return None;
            };
            let Ok(reply) = DecisionReply::parse_json(&bytes) else {
                return None;
            };
            if reply.id() != pending.id() || reply.decision() != DecisionValue::Allow {
                let current = current_state(peer.as_ref(), &session, &call);
                let outcome = pending.resolve(elapsed_ms(start), &reply, &current);
                audit.finish(outcome.into_record());
                return None;
            }
            audit.pending = Some(DenialReason::Cancelled);
            let check: DispatchCheck = Box::new(move || {
                let current = current_state(peer.as_ref(), &session, &call);
                let outcome = pending.resolve(elapsed_ms(start), &reply, &current);
                if !outcome.is_allowed() {
                    audit.finish(outcome.into_record());
                    return None;
                }
                Some(Box::new(move || audit.finish(outcome.into_record())))
            });
            Some(check)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_core::{ApprovalId, ApprovedScope, CallId, M0_REVISION, NormalizedArgs, RunId, ToolId};
    use nxa_extensions::decision::{OutcomeReason, ProviderBinding};
    use nxa_runtime::runtime::DispatchPermit;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    const ALLOW: &str =
        r#"{"id":"decision-appr-1","decision":"allow","reason":"approved after review"}"#;

    type AuditSink = Arc<Mutex<Vec<DecisionRecord>>>;

    enum Reply {
        Value(Value),
        AllowRequestedId,
        None,
        Pending,
    }

    struct FakePeer {
        live: AtomicBool,
        granted: AtomicBool,
        switched: AtomicBool,
        switched_project: AtomicBool,
        epoch: AtomicU64,
        calls: Mutex<Vec<(String, Value, Duration)>>,
        replies: Mutex<VecDeque<Reply>>,
    }

    impl FakePeer {
        fn new(reply: Reply) -> Self {
            Self {
                live: AtomicBool::new(true),
                granted: AtomicBool::new(true),
                switched: AtomicBool::new(false),
                switched_project: AtomicBool::new(false),
                epoch: AtomicU64::new(2),
                calls: Mutex::new(Vec::new()),
                replies: Mutex::new(VecDeque::from([reply])),
            }
        }

        fn calls(&self) -> Vec<(String, Value, Duration)> {
            self.calls.lock().expect("calls lock").clone()
        }
    }

    impl Endpoint for FakePeer {
        fn has(&self, capability: &str) -> bool {
            capability == CAPABILITY_DECISION && self.granted.load(Ordering::SeqCst)
        }

        fn live(&self) -> bool {
            self.live.load(Ordering::SeqCst)
        }

        fn epoch(&self) -> u64 {
            if self.switched.load(Ordering::SeqCst) {
                3
            } else {
                self.epoch.load(Ordering::SeqCst)
            }
        }

        fn connection(&self) -> &str {
            "peer-0123456789abcdef0123456789abcdef"
        }

        fn principal(&self) -> &str {
            "provider-1"
        }

        fn installation(&self) -> &str {
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        }

        fn project(&self) -> &str {
            if self.switched_project.load(Ordering::SeqCst) {
                "other"
            } else {
                "default"
            }
        }

        fn call_async<'a>(
            &'a self,
            op: &'a str,
            body: Value,
            timeout: Duration,
        ) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>> {
            let id = body["id"].clone();
            self.calls
                .lock()
                .expect("calls lock")
                .push((op.to_owned(), body, timeout));
            let reply = self
                .replies
                .lock()
                .expect("replies lock")
                .pop_front()
                .unwrap_or(Reply::None);
            Box::pin(async move {
                match reply {
                    Reply::Value(value) => Some(value),
                    Reply::AllowRequestedId => {
                        Some(serde_json::json!({"id":id,"decision":"allow"}))
                    }
                    Reply::None => None,
                    Reply::Pending => std::future::pending::<Option<Value>>().await,
                }
            })
        }
    }

    fn approval_call() -> ApprovalBinding {
        ApprovalBinding::new(
            ApprovalId::new("appr-1").expect("approval id"),
            RunId::new("run-1").expect("run id"),
            CallId::new("call-1").expect("call id"),
            ToolId::new("host_exec", M0_REVISION).expect("tool id"),
            NormalizedArgs::new(r#"{"argv":["true"]}"#).expect("arguments"),
            ApprovedScope::new("command:true").expect("scope"),
            Duration::from_secs(120),
            7,
        )
    }

    fn provider(reply: Reply) -> (Arc<FakePeer>, Arc<Decisions>, AuditSink) {
        let peer = Arc::new(FakePeer::new(reply));
        let records = Arc::new(Mutex::new(Vec::new()));
        let sink = records.clone();
        let decisions = Arc::new(Decisions::new(
            peer.clone(),
            Arc::new(move |record| sink.lock().expect("records lock").push(record)),
        ));
        (peer, decisions, records)
    }

    fn audit_log(records: &AuditSink) -> Vec<DecisionRecord> {
        records.lock().expect("records lock").clone()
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

    fn allow_value() -> Value {
        serde_json::from_str(ALLOW).expect("allow value")
    }

    #[test]
    fn authorized_peer_allow_is_bound_asked_once_and_consumed_once() {
        let (peer, decisions, records) = provider(Reply::Value(allow_value()));
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        let permit = executor()
            .block_on(decisions.request(
                &session,
                &call,
                ToolAccess::Process,
                Instant::now() + Duration::from_secs(30),
            ))
            .expect("allow yields a single-use permit");
        let calls = peer.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, CAPABILITY_DECISION);
        assert!(calls[0].2 > Duration::ZERO && calls[0].2 <= Duration::from_secs(30));
        let body = &calls[0].1;
        assert_eq!(body["id"], "decision-appr-1");
        assert_eq!(body["tool"], "host_exec");
        assert_eq!(body["action"], "execute");
        assert_eq!(body["effects"], serde_json::json!(["process", "unknown"]));
        let resources = body["resources"].as_array().expect("resources array");
        assert_eq!(resources.len(), 1);
        assert!(
            resources[0]
                .as_str()
                .is_some_and(|resource| resource.starts_with("scope-"))
        );
        assert!(body.get("context_ref").is_none());
        let preview = body["preview"].as_str().expect("preview string");
        assert!(preview.contains("host_exec"));
        assert!(preview.chars().count() <= MAX_PREVIEW_CHARS);
        assert!(
            body["timeout_ms"]
                .as_u64()
                .is_some_and(|timeout| timeout > 0 && timeout <= MAX_TIMEOUT_MS)
        );
        assert!(
            audit_log(&records).is_empty(),
            "allow is audited on consumption"
        );
        assert!(permit());
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].decision_id, "decision-appr-1");
        assert_eq!(records[0].source, DecisionSource::Provider);
        assert_eq!(records[0].outcome, DecisionOutcome::Allowed);
        assert_eq!(records[0].reason.code(), OutcomeReason::AllowedProvider);
        assert_eq!(records[0].reason.detail(), Some("approved after review"));
    }

    #[test]
    fn provider_deny_is_terminal_and_redacts_untrusted_reason() {
        let (peer, decisions, records) = provider(Reply::Value(serde_json::json!({
            "id":"decision-appr-1",
            "decision":"deny",
            "reason":"Outside /private/file password=hunter2"
        })));
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_none()
        );
        assert_eq!(peer.calls().len(), 1);
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source, DecisionSource::Provider);
        assert_eq!(records[0].outcome, DecisionOutcome::Denied);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::ProviderDenied)
        );
        let detail = records[0].reason.detail().expect("redacted detail");
        assert!(!detail.contains("/private/file"));
        assert!(!detail.contains("hunter2"));
        assert!(detail.contains("[path]"));
        assert!(detail.contains("[redacted]"));
    }

    #[tokio::test]
    async fn revocation_on_tool_started_denies_without_auditing_an_allow() {
        use nxa_core::{
            CommandReply, EffectState, EventPayload, ExecutionStatus, Limits, RequestId,
            RunOutcome, SubmitCommand, ToolRegistration,
        };
        use nxa_fakes::{FakeProvider, FakeTool, candidate, tool_turn};
        use nxa_runtime::{Policy, RuntimeConfig};

        let (peer, decisions, records) = provider(Reply::AllowRequestedId);
        let write = Arc::new(FakeTool::mutation());
        let model = FakeProvider::new(vec![tool_turn(vec![candidate(
            "write",
            "ref",
            "host_write",
            r#"{"path":"file"}"#,
        )])]);
        let (runtime, mut streams) = Runtime::try_new(
            RuntimeConfig {
                limits: Limits::m0_test(),
                policy: Policy::m0_test(),
                has_approval_handler: true,
            },
            Arc::new(model),
            vec![ToolRegistration::mutation(write.clone())],
        )
        .unwrap();
        let live = Arc::new(AtomicBool::new(true));
        let authority = live.clone();
        let runtime = runtime
            .with_decision_provider(decisions)
            .with_authority(move || authority.load(Ordering::SeqCst))
            .with_event_observer(move |event| {
                if matches!(event.payload(), EventPayload::ToolStarted(_)) {
                    live.store(false, Ordering::SeqCst);
                }
            });
        let command = SubmitCommand::new(
            RequestId::new("request").unwrap(),
            SessionId::new("session").unwrap(),
            "write",
            "test",
        )
        .unwrap();
        assert_eq!(
            runtime.submit(command).await.reply(),
            CommandReply::Accepted
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut started = false;
            let mut denied = false;
            loop {
                let event = streams.control.recv().await.expect("control event");
                match event.payload() {
                    EventPayload::ToolStarted(_) => started = true,
                    EventPayload::ToolFinished(info) => {
                        assert!(started);
                        assert_eq!(info.outcome.status(), ExecutionStatus::Denied);
                        assert_eq!(info.outcome.effect(), EffectState::NotStarted);
                        denied = true;
                    }
                    EventPayload::RunFinished(finished) => {
                        assert_eq!(finished.outcome(), RunOutcome::Refused);
                        assert!(denied);
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("refused run terminated");
        assert_eq!(peer.calls().len(), 1);
        assert_eq!(write.execution_count(), 0);
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source, DecisionSource::Engine);
        assert_eq!(records[0].outcome, DecisionOutcome::Denied);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::Cancelled)
        );
    }

    #[test]
    fn malformed_unknown_or_wrong_id_replies_deny_without_permit() {
        let base = |decision: &str| serde_json::json!({"id":"decision-appr-1","decision":decision});
        let cases = [
            (serde_json::json!({}), DenialReason::MalformedReply),
            (
                serde_json::json!({
                    "id":"decision-appr-1","decision":"allow","extra":true
                }),
                DenialReason::MalformedReply,
            ),
            (
                serde_json::json!({"id":"decision-appr-1","decision":"allow-session"}),
                DenialReason::MalformedReply,
            ),
            (
                serde_json::json!({"id":"decision-appr-1","decision":"allow","reason":""}),
                DenialReason::MalformedReply,
            ),
            (
                serde_json::json!({"id":"decision-other","decision":"allow"}),
                DenialReason::WrongId,
            ),
            (base("deny"), DenialReason::ProviderDenied),
        ];
        for (reply, expected) in cases {
            let (peer, decisions, records) = provider(Reply::Value(reply));
            let session = SessionId::new("session-1").expect("session");
            let call = approval_call();
            assert!(
                executor()
                    .block_on(decisions.request(
                        &session,
                        &call,
                        ToolAccess::Process,
                        Instant::now() + Duration::from_secs(30),
                    ))
                    .is_none(),
                "{expected:?} must not yield a permit"
            );
            assert_eq!(peer.calls().len(), 1, "{expected:?}");
            let records = audit_log(&records);
            assert_eq!(records.len(), 1, "{expected:?} must audit once");
            assert_eq!(records[0].outcome, DecisionOutcome::Denied);
            assert_eq!(
                records[0].reason.code(),
                OutcomeReason::Denied(expected),
                "{expected:?}"
            );
        }
    }

    #[test]
    fn human_only_and_ungranted_calls_never_contact_the_peer() {
        let (peer, decisions, records) = provider(Reply::Value(allow_value()));
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Unknown,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_none()
        );
        assert!(peer.calls().is_empty());
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source, DecisionSource::Engine);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::HumanOnly)
        );

        let (peer, decisions, records) = provider(Reply::Value(allow_value()));
        peer.granted.store(false, Ordering::SeqCst);
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_none()
        );
        assert!(peer.calls().is_empty());
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::NotDelegated)
        );

        let (peer, decisions, records) = provider(Reply::Value(allow_value()));
        peer.live.store(false, Ordering::SeqCst);
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_none()
        );
        assert!(peer.calls().is_empty());
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::ProviderUnavailable)
        );

        let background = ApprovalBinding::new(
            ApprovalId::new("appr-2").expect("approval id"),
            RunId::new("run-1").expect("run id"),
            CallId::new("call-2").expect("call id"),
            ToolId::new("host_exec", M0_REVISION).expect("tool id"),
            NormalizedArgs::new(r#"{"argv":["true"],"background":true}"#).expect("arguments"),
            ApprovedScope::new("exec:background").expect("scope"),
            Duration::from_secs(120),
            7,
        );
        let (peer, decisions, records) = provider(Reply::Value(allow_value()));
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &background,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_none()
        );
        assert!(peer.calls().is_empty());
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::HumanOnly)
        );
    }

    #[test]
    fn expired_missing_disconnected_and_timed_out_calls_deny() {
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();

        let (peer, decisions, records) = provider(Reply::Value(allow_value()));
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() - Duration::from_secs(1),
                ))
                .is_none()
        );
        assert!(peer.calls().is_empty());
        assert_eq!(
            audit_log(&records)[0].reason.code(),
            OutcomeReason::Denied(DenialReason::Expired)
        );

        for (reply, expected) in [
            (Reply::None, DenialReason::Disconnected),
            (Reply::Pending, DenialReason::Expired),
        ] {
            let (peer, decisions, records) = provider(reply);
            let deadline = Instant::now() + Duration::from_millis(250);
            assert!(
                executor()
                    .block_on(decisions.request(&session, &call, ToolAccess::Process, deadline,))
                    .is_none()
            );
            assert_eq!(peer.calls().len(), 1);
            let records = audit_log(&records);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].source, DecisionSource::Engine);
            assert_eq!(records[0].reason.code(), OutcomeReason::Denied(expected));
        }
    }

    #[test]
    fn grant_revocation_and_disconnect_between_answer_and_dispatch_deny() {
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        for (revoke_grant, expected) in [
            (true, DenialReason::ProviderRevoked),
            (false, DenialReason::Disconnected),
        ] {
            let (peer, decisions, records) = provider(Reply::Value(allow_value()));
            let permit = executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .expect("authorized answer before revocation");
            if revoke_grant {
                peer.granted.store(false, Ordering::SeqCst);
            } else {
                peer.live.store(false, Ordering::SeqCst);
            }
            assert!(!permit(), "{expected:?} must deny at dispatch");
            let records = audit_log(&records);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].source, DecisionSource::Engine);
            assert_eq!(records[0].reason.code(), OutcomeReason::Denied(expected));
        }
    }

    #[test]
    fn revocation_after_permit_consumption_denies_later_calls() {
        let (peer, decisions, records) = provider(Reply::Value(allow_value()));
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        let permit = executor()
            .block_on(decisions.request(
                &session,
                &call,
                ToolAccess::Process,
                Instant::now() + Duration::from_secs(30),
            ))
            .expect("allow before revocation");
        assert!(permit());
        peer.granted.store(false, Ordering::SeqCst);
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_none()
        );
        let records = audit_log(&records);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].outcome, DecisionOutcome::Allowed);
        assert_eq!(records[1].outcome, DecisionOutcome::Denied);
        assert_eq!(
            records[1].reason.code(),
            OutcomeReason::Denied(DenialReason::NotDelegated)
        );
    }

    #[test]
    fn changed_provider_binding_or_project_at_dispatch_denies() {
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        for (change_project, expected) in [
            (false, DenialReason::ChangedProvider),
            (true, DenialReason::ChangedProject),
        ] {
            let (peer, decisions, records) = provider(Reply::Value(allow_value()));
            let permit = executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .expect("answer before identity change");
            if change_project {
                peer.switched_project.store(true, Ordering::SeqCst);
            } else {
                peer.switched.store(true, Ordering::SeqCst);
            }
            assert!(!permit());
            let records = audit_log(&records);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].reason.code(), OutcomeReason::Denied(expected));
        }
    }

    #[test]
    fn dropped_pending_request_audits_cancelled_once() {
        let (peer, decisions, records) = provider(Reply::Pending);
        let session = SessionId::new("session-1").expect("session");
        let call = approval_call();
        let runtime = executor();
        runtime.block_on(async {
            let mut future = decisions.request(
                &session,
                &call,
                ToolAccess::Process,
                Instant::now() + Duration::from_secs(30),
            );
            assert!(matches!(poll_once(&mut future), std::task::Poll::Pending));
            assert_eq!(peer.calls().len(), 1);
            drop(future);
        });
        let records = audit_log(&records);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source, DecisionSource::Engine);
        assert_eq!(
            records[0].reason.code(),
            OutcomeReason::Denied(DenialReason::Cancelled)
        );
    }

    #[test]
    fn preview_omits_raw_arguments_and_redacts_scope_tokens() {
        let (peer, decisions, _) = provider(Reply::Value(allow_value()));
        let session = SessionId::new("session-1").expect("session");
        let call = ApprovalBinding::new(
            ApprovalId::new("appr-1").expect("approval id"),
            RunId::new("run-1").expect("run id"),
            CallId::new("call-3").expect("call id"),
            ToolId::new("host_exec", M0_REVISION).expect("tool id"),
            NormalizedArgs::new(r#"{"argv":["true"],"api_key":"super-secret"}"#)
                .expect("arguments"),
            ApprovedScope::new("command:curl /private/file password=hunter2").expect("scope"),
            Duration::from_secs(120),
            7,
        );
        assert!(
            executor()
                .block_on(decisions.request(
                    &session,
                    &call,
                    ToolAccess::Process,
                    Instant::now() + Duration::from_secs(30),
                ))
                .is_some()
        );
        let calls = peer.calls();
        let preview = calls[0].1["preview"].as_str().expect("preview string");
        assert!(preview.contains("host_exec"));
        assert!(preview.contains("[path]"));
        assert!(preview.contains("[redacted]"));
        assert!(!preview.contains("/private/file"));
        assert!(!preview.contains("hunter2"));
        assert!(!preview.contains("super-secret"));
        assert!(!preview.contains("api_key"));
        assert!(!preview.contains("curl"));
    }

    #[test]
    fn provider_binding_uses_exact_peer_identity_and_grant() {
        let peer = FakePeer::new(Reply::None);
        let binding: ProviderBinding = provider_binding(&peer);
        assert_eq!(binding.principal, "provider-1");
        assert_eq!(
            binding.installation,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert_eq!(binding.connection, "peer-0123456789abcdef0123456789abcdef");
        assert_eq!(binding.epoch, 2);
        assert_eq!(binding.grant_generation, 2);
        assert!(binding.is_authorized());
        peer.granted.store(false, Ordering::SeqCst);
        assert!(!provider_binding(&peer).is_authorized());
    }
}
