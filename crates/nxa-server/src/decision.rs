//! Operator-installed adapter between runtime approvals and Candidate 3.
//! No HTTP route or transport capability installs a broker.

use nxa_core::{ApprovalBinding, SessionId, ToolAccess};
use nxa_extensions::contribution::{self, ContextProjection, ContextRef, DecisionContexts};
use nxa_extensions::decision::*;
#[cfg(test)]
use nxa_runtime::runtime::DispatchPermit;
use nxa_runtime::runtime::{DecisionFuture, DecisionProvider, DispatchCheck};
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
    pub context: Option<ContextProjection>,
    pub deadline: Instant,
}

pub type Answer =
    std::pin::Pin<Box<dyn Future<Output = Option<(ProviderBinding, Vec<u8>)>> + Send>>;

/// `ask` authenticates the responder independently of the reply body.
/// Synchronous methods must be bounded and may not perform I/O or reenter
/// the runtime. Audit receives only the bounded host record.
pub trait DecisionHost: Send + Sync {
    fn project(&self, id: &str, session: &SessionId, call: &ApprovalBinding) -> Option<Proposal>;
    fn ask(
        &self,
        provider: &ProviderBinding,
        request: &DecisionRequest,
        context: Option<DecisionRead>,
    ) -> Answer;
    fn record(&self, record: DecisionRecord);
    /// Withdraw any outstanding callback and context reference, including
    /// when cancellation drops a future before its first poll.
    fn withdraw(&self, id: &str);
}

/// Frozen by the trusted owner at run admission, independently of proposals.
pub struct Broker {
    pub host: Arc<dyn DecisionHost>,
    pub initiator: AuthorityContext,
    pub provider: ProviderBinding,
    pub operation: String,
    pub dependencies: Vec<DependencyBinding>,
}

#[derive(Clone)]
pub struct DecisionRead {
    contexts: Arc<Mutex<DecisionContexts>>,
    reference: ContextRef,
    provider: contribution::ProviderBinding,
    binding: DecisionBinding,
    state: Arc<Mutex<CurrentState>>,
    start: Instant,
}

impl DecisionRead {
    /// The adapter authenticates the reader; the opaque ID alone grants nothing.
    pub fn read(
        &self,
        reader: &ProviderBinding,
        decision: &str,
        reference: &str,
    ) -> Option<ContextProjection> {
        if reader != &self.binding.provider || reference != self.reference.as_str() {
            return None;
        }
        let live = self.state.lock().ok()?;
        let mut contexts = self.contexts.lock().ok()?;
        contexts
            .read(
                &self.reference,
                decision,
                &self.provider,
                self.start.elapsed().as_millis() as u64,
                || {
                    live.binding == self.binding
                        && live.context_access_granted
                        && !live.initiator_revoked
                        && !live.provider_revoked
                        && !live.cancelled
                        && !live.disconnected
                        && live.budget_available
                        && live.evidence == EvidenceState::Sufficient
                },
            )
            .ok()
            .cloned()
    }
}

impl Broker {
    /// Only the trusted composition root can install this per-submission
    /// policy. The caller retains the original handle for operator commands.
    pub fn attach(self, runtime: nxa_runtime::Runtime) -> nxa_runtime::Runtime {
        runtime.with_decision_provider(Arc::new(self))
    }
}

struct Withdrawal(Arc<dyn DecisionHost>, String, Option<DecisionRead>);

/// Moves with the dispatch permit so cancellation during persistence also
/// settles the decision, without recording an allow before consumption.
struct Audit {
    host: Arc<dyn DecisionHost>,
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
        self.host.record(record);
    }
}

impl Drop for Audit {
    fn drop(&mut self) {
        if let Some(reason) = self.pending {
            self.host.record(DecisionRecord::denied(
                &self.id,
                DecisionSource::Engine,
                reason,
            ));
        }
    }
}

impl Drop for Withdrawal {
    fn drop(&mut self) {
        if let Some(read) = &self.2
            && let Ok(mut contexts) = read.contexts.lock()
        {
            contexts.settle(&self.1);
        }
        self.0.withdraw(&self.1);
    }
}

fn hard_denied_reason(state: &CurrentState) -> DenialReason {
    if state.initiator_revoked {
        DenialReason::InitiatorRevoked
    } else if state.provider_revoked {
        DenialReason::ProviderRevoked
    } else if state.cancelled {
        DenialReason::Cancelled
    } else if state.disconnected {
        DenialReason::Disconnected
    } else if !state.budget_available {
        DenialReason::BudgetUnavailable
    } else {
        DenialReason::HardDenied
    }
}

fn route_denial_reason(route: PolicyRoute, state: &CurrentState) -> Option<DenialReason> {
    match route {
        PolicyRoute::AskDecisionProvider => None,
        PolicyRoute::Deny(DenialReason::HardDenied) => Some(hard_denied_reason(state)),
        PolicyRoute::Deny(reason) => Some(reason),
        PolicyRoute::Proceed | PolicyRoute::AskOperator => Some(DenialReason::HardDenied),
    }
}

fn context_setup_denial_reason(error: contribution::ContributionError) -> DenialReason {
    match error {
        contribution::ContributionError::Expired => DenialReason::Expired,
        contribution::ContributionError::Limit => DenialReason::Capacity,
        contribution::ContributionError::Conflict => DenialReason::DuplicateId,
        contribution::ContributionError::Invalid
        | contribution::ContributionError::Forbidden
        | contribution::ContributionError::Stale { .. } => DenialReason::InvalidRequest,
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
        let host = self.host.clone();
        let expected = DecisionBinding {
            initiator: self.initiator.clone(),
            provider: self.provider.clone(),
            session: session.as_str().to_owned(),
            run: call.run().as_str().to_owned(),
            call: call.call().as_str().to_owned(),
            tool: call.tool().name().to_owned(),
            tool_revision: call.tool().revision().to_string(),
            arguments_digest: normalized_arguments_digest(call.args().as_str().as_bytes()),
            scope: call.scope().as_str().to_owned(),
            policy_revision: u64::from(call.policy_revision()),
            operation: self.operation.clone(),
            dependencies: self.dependencies.clone(),
        };
        let session = session.clone();
        let call = call.clone();
        let id = format!("decision-{}", call.approval().as_str());
        let mut audit = Audit {
            host: host.clone(),
            id: id.clone(),
            pending: Some(DenialReason::Cancelled),
        };
        let mut withdrawal = Withdrawal(host.clone(), id.clone(), None);
        Box::pin(async move {
            let start = Instant::now();
            audit.pending = Some(DenialReason::InvalidRequest);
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
            if let Some(reason) = route_denial_reason(route, &state) {
                return audit.deny(reason);
            }
            if let Some(reason) = binding.first_change(&expected) {
                return audit.deny(reason);
            }
            // first_change canonicalizes dependencies for comparison; the
            // binding also requires the exact frozen dependency vector.
            if binding.dependencies != expected.dependencies {
                return audit.deny(DenialReason::ChangedDependencies);
            }
            if proposal.resources.is_empty() {
                return audit.deny(DenialReason::InsufficientEvidence);
            }
            let deadline_ms = deadline
                .min(proposal.deadline)
                .saturating_duration_since(start)
                .as_millis()
                .min(u128::from(MAX_TIMEOUT_MS)) as u64;
            if deadline_ms == 0 {
                return audit.deny(DenialReason::Expired);
            }
            if let Some(projection) = proposal.context {
                if !state.context_access_granted {
                    return audit.deny(DenialReason::ContextUnavailable);
                }
                let p = &binding.provider;
                let Ok(provider) = contribution::ProviderBinding::new(
                    &p.principal,
                    &p.installation,
                    &p.connection,
                    p.grant_generation,
                ) else {
                    return audit.deny(DenialReason::InvalidRequest);
                };
                let Ok(scope) =
                    contribution::DecisionBinding::new(&id, provider.clone(), deadline_ms)
                else {
                    return audit.deny(DenialReason::InvalidRequest);
                };
                let mut contexts = DecisionContexts::new();
                let reference =
                    match contexts.issue(scope, projection, start.elapsed().as_millis() as u64) {
                        Ok(reference) => reference,
                        Err(error) => return audit.deny(context_setup_denial_reason(error)),
                    };
                withdrawal.2 = Some(DecisionRead {
                    contexts: Arc::new(Mutex::new(contexts)),
                    reference,
                    provider,
                    binding: binding.clone(),
                    state: proposal.state.clone(),
                    start,
                });
            }
            let request = DecisionRequest {
                id,
                tool: binding.tool.clone(),
                action,
                resources: proposal.resources,
                effects: vec![effect, DecisionEffect::Unknown],
                context_ref: withdrawal
                    .2
                    .as_ref()
                    .map(|read| read.reference.as_str().to_owned()),
                preview: proposal.preview,
                timeout_ms: deadline_ms,
            };
            let mut pending = match PendingDecision::bind(
                PendingDecisionSpec {
                    request,
                    binding: state.binding.clone(),
                    deadline_ms,
                    evidence: state.evidence,
                    context_access_granted: state.context_access_granted,
                },
                0,
            ) {
                Ok(pending) => pending,
                Err(error) => return audit.deny(error.denial_reason()),
            };
            let Some(timeout_ms) = pending.remaining_timeout_ms(start.elapsed().as_millis() as u64)
            else {
                return audit.deny(DenialReason::Expired);
            };
            let mut request = pending.request().clone();
            request.timeout_ms = timeout_ms;
            let expires = start + std::time::Duration::from_millis(deadline_ms);
            audit.pending = Some(DenialReason::Cancelled);
            let answer = tokio::time::timeout(
                expires.saturating_duration_since(Instant::now()),
                host.ask(&pending.binding().provider, &request, withdrawal.2.clone()),
            )
            .await;
            drop(withdrawal);
            audit.pending = Some(DenialReason::Expired);
            if Instant::now() >= expires {
                return None;
            }
            let answer = answer.ok()?;
            audit.pending = Some(DenialReason::Disconnected);
            let (responder, bytes) = answer?;
            if responder != pending.binding().provider {
                audit.pending = Some(DenialReason::ChangedProvider);
                drop(audit);
                return None;
            }
            audit.pending = Some(DenialReason::MalformedReply);
            let reply = DecisionReply::parse_json(&bytes).ok()?;
            if reply.id() != pending.id() || reply.decision() != DecisionValue::Allow {
                let live = proposal.state.lock().ok()?.clone();
                audit.finish(
                    pending
                        .resolve(start.elapsed().as_millis() as u64, &reply, &live)
                        .into_record(),
                );
                return None;
            }
            audit.pending = Some(DenialReason::Cancelled);
            let check: DispatchCheck = Box::new(move || {
                let current = proposal.state.lock().ok()?;
                let result = pending.resolve(start.elapsed().as_millis() as u64, &reply, &current);
                drop(current);
                if !result.is_allowed() {
                    audit.finish(result.into_record());
                    return None;
                }
                Some(Box::new(move || audit.finish(result.into_record())))
            });
            Some(check)
        })
    }
}
