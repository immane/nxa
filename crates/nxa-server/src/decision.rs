//! Operator-installed adapter between runtime approvals and Candidate 3.
//! No HTTP route or transport capability installs a broker.

use nxa_core::{ApprovalBinding, SessionId, ToolAccess};
use nxa_extensions::decision::*;
use nxa_runtime::runtime::{DecisionFuture, DecisionProvider, DispatchPermit};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[cfg(test)]
mod tests;

/// Produced only by the trusted policy owner for this exact pending call.
/// Return no proposal if required evidence cannot be safely projected.
pub struct Proposal {
    /// The authority owner updates this same cell for revocation, quota
    /// changes and disconnect until dispatch or loss of the permit.
    pub state: Arc<Mutex<CurrentState>>,
    pub human_only: bool,
    pub delegated: bool,
    pub preview: String,
    pub resources: Vec<String>,
    pub context_ref: Option<String>,
    pub deadline: Instant,
}

pub type Answer =
    std::pin::Pin<Box<dyn Future<Output = Option<(ProviderBinding, Vec<u8>)>> + Send>>;

/// `ask` authenticates the responder independently of the reply body.
/// Synchronous methods must be bounded and may not perform I/O or reenter
/// the runtime. Audit receives only the bounded host record.
pub trait DecisionHost: Send + Sync {
    fn project(&self, id: &str, session: &SessionId, call: &ApprovalBinding) -> Option<Proposal>;
    fn ask(&self, provider: &ProviderBinding, request: &DecisionRequest) -> Answer;
    fn record(&self, record: DecisionRecord);
    /// Withdraw any outstanding callback and context reference, including
    /// when cancellation drops a future before its first poll.
    fn withdraw(&self, id: &str);
}

pub struct Broker(pub Arc<dyn DecisionHost>);

impl Broker {
    /// Only the trusted composition root can install this per-submission
    /// policy. The caller retains the original handle for operator commands.
    pub fn attach(self, runtime: nxa_runtime::Runtime) -> nxa_runtime::Runtime {
        runtime.with_decision_provider(Arc::new(self))
    }
}

struct Withdrawal(Arc<dyn DecisionHost>, String);

impl Drop for Withdrawal {
    fn drop(&mut self) {
        self.0.withdraw(&self.1);
    }
}

impl DecisionProvider for Broker {
    fn request(
        &self,
        session: &SessionId,
        call: &ApprovalBinding,
        access: ToolAccess,
        deadline: Instant,
    ) -> DecisionFuture {
        let host = self.0.clone();
        let session = session.clone();
        let call = call.clone();
        Box::pin(async move {
            let start = Instant::now();
            let id = format!("decision-{}", call.approval().as_str());
            let withdrawal = Withdrawal(host.clone(), id.clone());
            let proposal = host.project(&id, &session, &call)?;
            let state = proposal.state.lock().ok()?.clone();
            let binding = &state.binding;
            let (action, effect) = match access {
                ToolAccess::Read => (ToolAction::Read, DecisionEffect::Read),
                ToolAccess::Mutation => (ToolAction::Mutate, DecisionEffect::Write),
                ToolAccess::Process => (ToolAction::Execute, DecisionEffect::Process),
                ToolAccess::Unknown => return None,
            };
            let route = route_policy(&PolicyFacts {
                hard_denied: state.cancelled
                    || state.initiator_revoked
                    || state.provider_revoked
                    || state.disconnected
                    || !state.budget_available,
                read_only: false, // the runtime rejects read-only calls before this port
                action,
                approval_required: true,
                approval_policy: ApprovalPolicy::External,
                operator_available: false,
                human_only: proposal.human_only,
                externally_delegated: proposal.delegated,
                provider: binding.provider.readiness(true),
            });
            if route != PolicyRoute::AskDecisionProvider
                || binding.session != session.as_str()
                || binding.run != call.run().as_str()
                || binding.call != call.call().as_str()
                || binding.tool != call.tool().name()
                || binding.tool_revision != call.tool().revision().to_string()
                || binding.arguments_digest
                    != normalized_arguments_digest(call.args().as_str().as_bytes())
                || binding.scope != call.scope().as_str()
                || binding.policy_revision != u64::from(call.policy_revision())
                || proposal.resources.is_empty()
            {
                return None;
            }
            let deadline_ms = deadline
                .min(proposal.deadline)
                .saturating_duration_since(start)
                .as_millis()
                .min(u128::from(MAX_TIMEOUT_MS)) as u64;
            let request = DecisionRequest {
                id,
                tool: binding.tool.clone(),
                action,
                resources: proposal.resources,
                effects: vec![effect, DecisionEffect::Unknown],
                context_ref: proposal.context_ref,
                preview: proposal.preview,
                timeout_ms: deadline_ms,
            };
            let mut pending = PendingDecision::bind(
                PendingDecisionSpec {
                    request,
                    binding: state.binding.clone(),
                    deadline_ms,
                    evidence: state.evidence,
                    context_access_granted: state.context_access_granted,
                },
                0,
            )
            .ok()?;
            let mut request = pending.request().clone();
            request.timeout_ms = pending.remaining_timeout_ms(start.elapsed().as_millis() as u64)?;
            let expires = start + std::time::Duration::from_millis(deadline_ms);
            let (responder, bytes) = tokio::time::timeout(
                expires.saturating_duration_since(Instant::now()),
                host.ask(&pending.binding().provider, &request),
            )
            .await
            .ok()??;
            drop(withdrawal);
            if responder != pending.binding().provider || Instant::now() >= expires {
                return None;
            }
            let reply = DecisionReply::parse_json(&bytes).ok()?;
            if reply.id() != pending.id() || reply.decision() != DecisionValue::Allow {
                host.record(
                    pending
                        .resolve(start.elapsed().as_millis() as u64, &reply, &state)
                        .into_record(),
                );
                return None;
            }
            let permit: DispatchPermit = Box::new(move || {
                let Ok(current) = proposal.state.lock() else {
                    return false;
                };
                let result = pending.resolve(start.elapsed().as_millis() as u64, &reply, &current);
                drop(current);
                let allow = result.is_allowed();
                host.record(result.into_record());
                allow
            });
            Some(permit)
        })
    }
}
