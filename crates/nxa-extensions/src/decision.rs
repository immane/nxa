//! Transport-neutral pre-dispatch decision gate for Candidate 3 peer v2.
//!
//! The module implements the typed policy routing table from
//! `docs/contracts/08-peer-negotiation.md` and `docs/design/06-security.md`,
//! plus a pending, single-use binding for delegated `approval.decision.v1`
//! decisions. It performs no I/O, reads no clock and owns no transport types:
//! callers supply monotonic millisecond readings and a current authority
//! snapshot. Every failure, missing/insufficient fact, malformed reply,
//! changed dependency, expiry or revocation resolves to a denial.
//!
//! Integration shape:
//!
//! 1. Call [`route_policy`] with the typed facts for one call.
//! 2. For [`PolicyRoute::AskDecisionProvider`], build a
//!    [`PendingDecisionSpec`] and bind it with [`PendingDecision::bind`] or
//!    [`DecisionGate::bind`]. Send [`DecisionRequest::to_json`] with the
//!    returned request and the provider's remaining timeout.
//! 3. Parse replies with [`DecisionReply::parse_json`] (or construct a
//!    validated [`DecisionReply`]) and resolve at the point of effect with
//!    [`PendingDecision::resolve`] / [`DecisionGate::resolve`] and the current
//!    [`CurrentState`]. Only [`GateOutcome::Allow`] carries a non-cloneable
//!    [`DispatchAuthorization`]; a pending binding authorizes at most once.

use std::collections::HashMap;
use std::fmt;

use serde_json::{Map, Value};

pub const CAPABILITY_DECISION: &str = "approval.decision.v1";
pub const MAX_ID_CHARS: usize = 128;
pub const MAX_PREVIEW_CHARS: usize = 2048;
pub const MAX_REASON_CHARS: usize = 512;
pub const MAX_RESOURCES: usize = 16;
pub const MAX_EFFECTS: usize = 6;
pub const MAX_TIMEOUT_MS: u64 = 30_000;
pub const MAX_DEPENDENCIES: usize = 16;
pub const MAX_SCOPE_BYTES: usize = 1024;
pub const MAX_PENDING: usize = 32;
pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
/// Closed Decision object bound. Allows maximum escaped `id` and `reason`
/// values while staying small enough to reject abusive replies early.
const MAX_REPLY_BYTES: usize = 8 * 1024;

/// Closed tool action vocabulary from the peer v2 schema.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolAction {
    Read,
    Mutate,
    Execute,
    Unknown,
}

impl ToolAction {
    #[must_use]
    pub fn is_read(self) -> bool {
        matches!(self, Self::Read)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Mutate => "mutate",
            Self::Execute => "execute",
            Self::Unknown => "unknown",
        }
    }
}

/// Conservative potential-effect vocabulary from the peer v2 schema.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionEffect {
    Read,
    Write,
    Process,
    Network,
    Irreversible,
    Unknown,
}

impl DecisionEffect {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Process => "process",
            Self::Network => "network",
            Self::Irreversible => "irreversible",
            Self::Unknown => "unknown",
        }
    }
}

/// Operator-selected approval policy. Only the operator selects this value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalPolicy {
    Deny,
    Manual,
    External,
}

/// Availability and authorization of the designated external provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderReadiness {
    Unavailable,
    Unauthorized,
    Available,
}

/// Typed facts consumed by the Candidate 3 policy routing table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PolicyFacts {
    pub hard_denied: bool,
    pub read_only: bool,
    pub action: ToolAction,
    pub approval_required: bool,
    pub approval_policy: ApprovalPolicy,
    pub operator_available: bool,
    pub human_only: bool,
    pub externally_delegated: bool,
    pub provider: ProviderReadiness,
}

/// Typed route result. `Deny` never prompts; `AskOperator` is the trusted
/// operator surface; `AskDecisionProvider` requires a bound pending decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyRoute {
    Proceed,
    Deny(DenialReason),
    AskOperator,
    AskDecisionProvider,
}

/// Applies the first matching Candidate 3 policy row.
#[must_use]
pub fn route_policy(facts: &PolicyFacts) -> PolicyRoute {
    if facts.hard_denied {
        return PolicyRoute::Deny(DenialReason::HardDenied);
    }
    if facts.read_only && (!facts.action.is_read() || facts.approval_required) {
        return PolicyRoute::Deny(DenialReason::ReadOnly);
    }
    if !facts.approval_required {
        return PolicyRoute::Proceed;
    }
    match facts.approval_policy {
        ApprovalPolicy::Deny => PolicyRoute::Deny(DenialReason::PolicyDeny),
        ApprovalPolicy::Manual => {
            if facts.operator_available {
                PolicyRoute::AskOperator
            } else {
                PolicyRoute::Deny(DenialReason::OperatorUnavailable)
            }
        }
        ApprovalPolicy::External => {
            if facts.human_only {
                return PolicyRoute::Deny(DenialReason::HumanOnly);
            }
            if !facts.externally_delegated {
                return PolicyRoute::Deny(DenialReason::NotDelegated);
            }
            match facts.provider {
                ProviderReadiness::Unauthorized => {
                    PolicyRoute::Deny(DenialReason::ProviderUnauthorized)
                }
                ProviderReadiness::Unavailable => {
                    PolicyRoute::Deny(DenialReason::ProviderUnavailable)
                }
                ProviderReadiness::Available => PolicyRoute::AskDecisionProvider,
            }
        }
    }
}

/// Static, safe denial reasons. No variant carries caller or provider text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DenialReason {
    HardDenied,
    ReadOnly,
    PolicyDeny,
    OperatorUnavailable,
    HumanOnly,
    NotDelegated,
    ProviderUnavailable,
    ProviderUnauthorized,
    ProviderDenied,
    MalformedReply,
    WrongId,
    InvalidRequest,
    Expired,
    Cancelled,
    Disconnected,
    InitiatorRevoked,
    ProviderRevoked,
    ChangedAuthority,
    ChangedProvider,
    ChangedSession,
    ChangedRun,
    ChangedCall,
    ChangedTool,
    ChangedArguments,
    ChangedScope,
    ChangedPolicy,
    ChangedOperation,
    ChangedDependencies,
    ChangedProject,
    ChangedBudgetOwner,
    InsufficientEvidence,
    ContextUnavailable,
    BudgetUnavailable,
    AlreadySettled,
    Stale,
    DuplicateId,
    Capacity,
}

impl DenialReason {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HardDenied => "hard-denied",
            Self::ReadOnly => "read-only",
            Self::PolicyDeny => "policy-deny",
            Self::OperatorUnavailable => "operator-unavailable",
            Self::HumanOnly => "human-only",
            Self::NotDelegated => "not-delegated",
            Self::ProviderUnavailable => "provider-unavailable",
            Self::ProviderUnauthorized => "provider-unauthorized",
            Self::ProviderDenied => "provider-denied",
            Self::MalformedReply => "malformed-reply",
            Self::WrongId => "wrong-id",
            Self::InvalidRequest => "invalid-request",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Disconnected => "disconnected",
            Self::InitiatorRevoked => "initiator-revoked",
            Self::ProviderRevoked => "provider-revoked",
            Self::ChangedAuthority => "changed-authority",
            Self::ChangedProvider => "changed-provider",
            Self::ChangedSession => "changed-session",
            Self::ChangedRun => "changed-run",
            Self::ChangedCall => "changed-call",
            Self::ChangedTool => "changed-tool",
            Self::ChangedArguments => "changed-arguments",
            Self::ChangedScope => "changed-scope",
            Self::ChangedPolicy => "changed-policy",
            Self::ChangedOperation => "changed-operation",
            Self::ChangedDependencies => "changed-dependencies",
            Self::ChangedProject => "changed-project",
            Self::ChangedBudgetOwner => "changed-budget-owner",
            Self::InsufficientEvidence => "insufficient-evidence",
            Self::ContextUnavailable => "context-unavailable",
            Self::BudgetUnavailable => "budget-unavailable",
            Self::AlreadySettled => "already-settled",
            Self::Stale => "stale",
            Self::DuplicateId => "duplicate-id",
            Self::Capacity => "capacity",
        }
    }
}

impl fmt::Display for DenialReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Safe outcome reason recorded with a decision. Denials are typed; allowed
/// outcomes name their source without carrying any provider text in the code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutcomeReason {
    AllowedDirect,
    AllowedOperator,
    AllowedProvider,
    Denied(DenialReason),
}

impl OutcomeReason {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllowedDirect => "allowed-direct",
            Self::AllowedOperator => "allowed-operator",
            Self::AllowedProvider => "allowed-provider",
            Self::Denied(reason) => reason.as_str(),
        }
    }
}

/// Source of the recorded decision outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionSource {
    Policy,
    Operator,
    Provider,
    Engine,
}

/// Whether execution was authorized or denied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionOutcome {
    Allowed,
    Denied,
}

/// Bounded, redacted, control-free reason safe for recording and display.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SafeReason {
    code: OutcomeReason,
    detail: Option<String>,
}

impl SafeReason {
    #[must_use]
    pub fn new(code: OutcomeReason) -> Self {
        Self { code, detail: None }
    }

    /// Redacts optional provider text before it enters any record. The text
    /// is treated as untrusted display material, never as binding input.
    #[must_use]
    pub fn with_detail(code: OutcomeReason, detail: Option<&str>) -> Self {
        let detail = detail.map(redact_reason).filter(|text| !text.is_empty());
        Self { code, detail }
    }

    #[must_use]
    pub fn code(&self) -> OutcomeReason {
        self.code
    }

    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }
}

/// Safe, bounded decision record. `decision_id` is already a validated opaque
/// ID; no raw provider text, arguments or paths appear outside redaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionRecord {
    pub decision_id: String,
    pub source: DecisionSource,
    pub outcome: DecisionOutcome,
    pub reason: SafeReason,
}

impl DecisionRecord {
    /// Records a direct/operator/provider allow with its source-specific safe
    /// reason code and no provider detail.
    #[must_use]
    pub fn allowed(decision_id: impl Into<String>, source: DecisionSource) -> Self {
        let code = match source {
            DecisionSource::Provider => OutcomeReason::AllowedProvider,
            DecisionSource::Operator => OutcomeReason::AllowedOperator,
            DecisionSource::Policy | DecisionSource::Engine => OutcomeReason::AllowedDirect,
        };
        Self {
            decision_id: decision_id.into(),
            source,
            outcome: DecisionOutcome::Allowed,
            reason: SafeReason::new(code),
        }
    }

    /// Records a static safe denial with no provider detail.
    #[must_use]
    pub fn denied(
        decision_id: impl Into<String>,
        source: DecisionSource,
        reason: DenialReason,
    ) -> Self {
        Self {
            decision_id: decision_id.into(),
            source,
            outcome: DecisionOutcome::Denied,
            reason: SafeReason::new(OutcomeReason::Denied(reason)),
        }
    }
}

fn engine_denied(decision_id: &str, reason: DenialReason) -> DecisionRecord {
    DecisionRecord::denied(decision_id, DecisionSource::Engine, reason)
}

fn is_valid_id(value: &str) -> bool {
    (1..=MAX_ID_CHARS).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-'))
}

fn is_valid_scope(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_SCOPE_BYTES && !value.chars().any(char::is_control)
}

fn is_valid_epoch(value: u64) -> bool {
    (1..=MAX_SAFE_INTEGER).contains(&value)
}

/// Exact single-use decision request shape from the peer v2 schema.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionRequest {
    pub id: String,
    pub tool: String,
    pub action: ToolAction,
    pub resources: Vec<String>,
    pub effects: Vec<DecisionEffect>,
    pub context_ref: Option<String>,
    pub preview: String,
    pub timeout_ms: u64,
}

impl DecisionRequest {
    fn validate(&self) -> Result<(), BindError> {
        if !is_valid_id(&self.id) || !is_valid_id(&self.tool) {
            return Err(BindError::InvalidRequest);
        }
        if self.resources.len() > MAX_RESOURCES {
            return Err(BindError::InvalidRequest);
        }
        for (index, resource) in self.resources.iter().enumerate() {
            if !is_valid_id(resource) || self.resources[..index].contains(resource) {
                return Err(BindError::InvalidRequest);
            }
        }
        if self.effects.is_empty() || self.effects.len() > MAX_EFFECTS {
            return Err(BindError::InvalidRequest);
        }
        for (index, effect) in self.effects.iter().enumerate() {
            if self.effects[..index].contains(effect) {
                return Err(BindError::InvalidRequest);
            }
        }
        if let Some(context_ref) = &self.context_ref
            && !is_valid_id(context_ref)
        {
            return Err(BindError::InvalidRequest);
        }
        let preview_chars = self.preview.chars().count();
        if preview_chars == 0 || preview_chars > MAX_PREVIEW_CHARS {
            return Err(BindError::InvalidRequest);
        }
        if !(1..=MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(BindError::InvalidRequest);
        }
        Ok(())
    }

    /// Builds the closed schema object for this request. The caller is
    /// responsible for placing it in a negotiated, authenticated transport.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut object: Map<String, Value> = Map::new();
        object.insert("id".into(), Value::String(self.id.clone()));
        object.insert("tool".into(), Value::String(self.tool.clone()));
        object.insert("action".into(), Value::String(self.action.as_str().into()));
        object.insert(
            "resources".into(),
            Value::Array(
                self.resources
                    .iter()
                    .map(|resource| Value::String(resource.clone()))
                    .collect(),
            ),
        );
        object.insert(
            "effects".into(),
            Value::Array(
                self.effects
                    .iter()
                    .map(|effect| Value::String(effect.as_str().into()))
                    .collect(),
            ),
        );
        if let Some(context_ref) = &self.context_ref {
            object.insert("context_ref".into(), Value::String(context_ref.clone()));
        }
        object.insert("preview".into(), Value::String(self.preview.clone()));
        object.insert("timeout_ms".into(), Value::from(self.timeout_ms));
        Value::Object(object)
    }
}

/// In-memory identity and grant context of the initiating participant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthorityContext {
    pub principal: String,
    pub installation: String,
    pub connection: String,
    pub epoch: u64,
    pub grant_generation: u64,
    pub project: String,
    pub budget_owner: String,
}

impl AuthorityContext {
    fn validate(&self) -> Result<(), BindError> {
        if !is_valid_id(&self.principal)
            || !is_valid_id(&self.installation)
            || !is_valid_id(&self.connection)
            || !is_valid_epoch(self.epoch)
            || !is_valid_epoch(self.grant_generation)
            || !is_valid_id(&self.project)
            || !is_valid_id(&self.budget_owner)
        {
            return Err(BindError::InvalidBinding);
        }
        Ok(())
    }
}

/// Separate decision-provider designation and grant binding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderBinding {
    pub principal: String,
    pub installation: String,
    pub connection: String,
    pub epoch: u64,
    pub grant_generation: u64,
    pub designated: bool,
    pub capability_granted: bool,
}

impl ProviderBinding {
    fn validate(&self) -> Result<(), BindError> {
        if !is_valid_id(&self.principal)
            || !is_valid_id(&self.installation)
            || !is_valid_id(&self.connection)
            || !is_valid_epoch(self.epoch)
            || !is_valid_epoch(self.grant_generation)
        {
            return Err(BindError::InvalidBinding);
        }
        Ok(())
    }

    #[must_use]
    pub fn is_authorized(&self) -> bool {
        self.designated && self.capability_granted
    }

    #[must_use]
    pub fn readiness(&self, available: bool) -> ProviderReadiness {
        if !self.is_authorized() {
            ProviderReadiness::Unauthorized
        } else if available {
            ProviderReadiness::Available
        } else {
            ProviderReadiness::Unavailable
        }
    }
}

/// One live dependency whose exact revision is part of the binding.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DependencyBinding {
    pub kind: String,
    pub id: String,
    pub revision: String,
}

fn canonical_dependencies(
    dependencies: &[DependencyBinding],
) -> Result<Vec<DependencyBinding>, BindError> {
    if dependencies.len() > MAX_DEPENDENCIES {
        return Err(BindError::InvalidDependency);
    }
    for dependency in dependencies {
        if !is_valid_id(&dependency.kind)
            || !is_valid_id(&dependency.id)
            || !is_valid_id(&dependency.revision)
        {
            return Err(BindError::InvalidDependency);
        }
    }
    let mut canonical = dependencies.to_vec();
    canonical.sort_unstable();
    for pair in canonical.windows(2) {
        if pair[0].kind == pair[1].kind && pair[0].id == pair[1].id {
            return Err(BindError::InvalidDependency);
        }
    }
    Ok(canonical)
}

/// Exact pending-decision binding tuple from Candidate 3.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionBinding {
    pub initiator: AuthorityContext,
    pub provider: ProviderBinding,
    pub session: String,
    pub run: String,
    pub call: String,
    pub tool: String,
    pub tool_revision: String,
    pub arguments_digest: [u8; 32],
    pub scope: String,
    pub policy_revision: u64,
    pub operation: String,
    pub dependencies: Vec<DependencyBinding>,
}

impl DecisionBinding {
    fn validate(&self) -> Result<(), BindError> {
        self.initiator.validate()?;
        self.provider.validate()?;
        if !is_valid_id(&self.session)
            || !is_valid_id(&self.run)
            || !is_valid_id(&self.call)
            || !is_valid_id(&self.tool)
            || !is_valid_id(&self.tool_revision)
            || !is_valid_scope(&self.scope)
            || self.policy_revision > MAX_SAFE_INTEGER
            || !is_valid_id(&self.operation)
        {
            return Err(BindError::InvalidBinding);
        }
        canonical_dependencies(&self.dependencies)?;
        Ok(())
    }

    /// Returns the first changed bound field, without any changed value.
    #[must_use]
    pub fn first_change(&self, current: &Self) -> Option<DenialReason> {
        if self.initiator != current.initiator {
            if self.initiator.principal != current.initiator.principal
                || self.initiator.installation != current.initiator.installation
                || self.initiator.connection != current.initiator.connection
                || self.initiator.epoch != current.initiator.epoch
                || self.initiator.grant_generation != current.initiator.grant_generation
            {
                return Some(DenialReason::ChangedAuthority);
            }
            if self.initiator.project != current.initiator.project {
                return Some(DenialReason::ChangedProject);
            }
            return Some(DenialReason::ChangedBudgetOwner);
        }
        if self.provider != current.provider {
            if self.provider.principal != current.provider.principal
                || self.provider.installation != current.provider.installation
                || self.provider.connection != current.provider.connection
                || self.provider.epoch != current.provider.epoch
                || self.provider.grant_generation != current.provider.grant_generation
            {
                return Some(DenialReason::ChangedProvider);
            }
            return Some(DenialReason::ProviderUnauthorized);
        }
        if self.session != current.session {
            return Some(DenialReason::ChangedSession);
        }
        if self.run != current.run {
            return Some(DenialReason::ChangedRun);
        }
        if self.call != current.call {
            return Some(DenialReason::ChangedCall);
        }
        if self.tool != current.tool || self.tool_revision != current.tool_revision {
            return Some(DenialReason::ChangedTool);
        }
        if self.arguments_digest != current.arguments_digest {
            return Some(DenialReason::ChangedArguments);
        }
        if self.scope != current.scope {
            return Some(DenialReason::ChangedScope);
        }
        if self.policy_revision != current.policy_revision {
            return Some(DenialReason::ChangedPolicy);
        }
        if self.operation != current.operation {
            return Some(DenialReason::ChangedOperation);
        }
        let current_dependencies = canonical_dependencies(&current.dependencies).ok();
        let own_dependencies = canonical_dependencies(&self.dependencies).ok();
        if own_dependencies != current_dependencies {
            return Some(DenialReason::ChangedDependencies);
        }
        None
    }
}

/// SHA-256 over the exact normalized argument bytes. Callers pass canonical
/// argument text; previews and display strings never enter this digest.
#[must_use]
pub fn normalized_arguments_digest(normalized_arguments: &[u8]) -> [u8; 32] {
    crate::control::sha256(normalized_arguments)
}

/// Whether required facts are complete enough to ask or allow. Insufficient
/// evidence always fails closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EvidenceState {
    Sufficient,
    Insufficient,
}

/// Input to one pending decision binding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingDecisionSpec {
    pub request: DecisionRequest,
    pub binding: DecisionBinding,
    /// Monotonic engine deadline, already intersected with approval, grant
    /// and run deadlines. The engine's deadline always wins.
    pub deadline_ms: u64,
    pub evidence: EvidenceState,
    /// Required only when `request.context_ref` is present; separate 26F
    /// context access is never implied by `approval.decision.v1`.
    pub context_access_granted: bool,
}

impl PendingDecisionSpec {
    #[must_use]
    pub fn new(request: DecisionRequest, binding: DecisionBinding, deadline_ms: u64) -> Self {
        Self {
            request,
            binding,
            deadline_ms,
            evidence: EvidenceState::Sufficient,
            context_access_granted: false,
        }
    }
}

/// Binding failures mapped by callers to fail-closed denials.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BindError {
    InvalidRequest,
    InvalidBinding,
    InvalidDependency,
    ProviderUnauthorized,
    InsufficientEvidence,
    ContextUnavailable,
    Expired,
    DuplicateId,
    Capacity,
}

impl BindError {
    #[must_use]
    pub fn denial_reason(self) -> DenialReason {
        match self {
            Self::InvalidRequest | Self::InvalidBinding | Self::InvalidDependency => {
                DenialReason::InvalidRequest
            }
            Self::ProviderUnauthorized => DenialReason::ProviderUnauthorized,
            Self::InsufficientEvidence => DenialReason::InsufficientEvidence,
            Self::ContextUnavailable => DenialReason::ContextUnavailable,
            Self::Expired => DenialReason::Expired,
            Self::DuplicateId => DenialReason::DuplicateId,
            Self::Capacity => DenialReason::Capacity,
        }
    }

    #[must_use]
    pub fn safe_reason(self) -> SafeReason {
        SafeReason::new(OutcomeReason::Denied(self.denial_reason()))
    }
}

/// Current live authority snapshot passed at resolution/dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CurrentState {
    pub binding: DecisionBinding,
    pub initiator_revoked: bool,
    pub provider_revoked: bool,
    pub cancelled: bool,
    pub disconnected: bool,
    pub evidence: EvidenceState,
    pub context_access_granted: bool,
    pub budget_available: bool,
}

#[cfg(test)]
impl CurrentState {
    /// Healthy continuation of an already valid binding. Callers flip flags
    /// as live authority, cancellation, connection, evidence or budget change.
    #[must_use]
    pub fn healthy(binding: DecisionBinding) -> Self {
        Self {
            binding,
            initiator_revoked: false,
            provider_revoked: false,
            cancelled: false,
            disconnected: false,
            evidence: EvidenceState::Sufficient,
            context_access_granted: true,
            budget_available: true,
        }
    }
}

/// Validated provider decision response. `reason` is already redacted and
/// bounded; raw provider text is never exposed or retained.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionReply {
    id: String,
    decision: DecisionValue,
    reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionValue {
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplyError {
    Malformed,
    UnknownField,
    InvalidId,
    InvalidDecision,
    InvalidReason,
}

impl ReplyError {
    #[must_use]
    pub fn denial_reason(self) -> DenialReason {
        match self {
            Self::InvalidId => DenialReason::WrongId,
            Self::Malformed | Self::UnknownField | Self::InvalidDecision | Self::InvalidReason => {
                DenialReason::MalformedReply
            }
        }
    }
}

impl DecisionReply {
    /// Constructs a validated reply. `reason` must obey the closed schema's
    /// 1..=512 character bound before redaction.
    pub fn new(
        id: impl Into<String>,
        decision: DecisionValue,
        reason: Option<&str>,
    ) -> Result<Self, ReplyError> {
        let id = id.into();
        if !is_valid_id(&id) {
            return Err(ReplyError::InvalidId);
        }
        let reason = match reason {
            Some(raw) => {
                let chars = raw.chars().count();
                if chars == 0 || chars > MAX_REASON_CHARS {
                    return Err(ReplyError::InvalidReason);
                }
                let redacted = redact_reason(raw);
                (!redacted.is_empty()).then_some(redacted)
            }
            None => None,
        };
        Ok(Self {
            id,
            decision,
            reason,
        })
    }

    /// Strictly parses one closed `Decision` JSON object, rejecting duplicate
    /// keys, unknown fields, trailing data, non-integral/oversize input and
    /// invalid enums or bounds.
    pub fn parse_json(bytes: &[u8]) -> Result<Self, ReplyError> {
        let text = std::str::from_utf8(bytes).map_err(|_| ReplyError::Malformed)?;
        let value = nxa_validation::parse_document_object(text, MAX_REPLY_BYTES)
            .map_err(|_| ReplyError::Malformed)?;
        let object = value.as_object().ok_or(ReplyError::Malformed)?;
        for key in object.keys() {
            if !matches!(key.as_str(), "id" | "decision" | "reason") {
                return Err(ReplyError::UnknownField);
            }
        }
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .ok_or(ReplyError::Malformed)?;
        let decision = match object.get("decision").and_then(Value::as_str) {
            Some("allow") => DecisionValue::Allow,
            Some("deny") => DecisionValue::Deny,
            Some(_) => return Err(ReplyError::InvalidDecision),
            None => return Err(ReplyError::Malformed),
        };
        let reason = match object.get("reason") {
            None => None,
            Some(Value::String(raw)) => Some(raw.as_str()),
            Some(_) => return Err(ReplyError::InvalidReason),
        };
        Self::new(id, decision, reason)
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn decision(&self) -> DecisionValue {
        self.decision
    }

    /// Returns the redacted, bounded provider detail when present.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}

/// A bound pending decision that can authorize dispatch at most once.
#[derive(Debug)]
pub struct PendingDecision {
    request: DecisionRequest,
    binding: DecisionBinding,
    expires_at_ms: u64,
    settled: bool,
}

impl PendingDecision {
    /// Validates and binds one pending decision. No wall clock is read: the
    /// effective deadline is the earlier of `deadline_ms` and
    /// `now_ms + request.timeout_ms`, capped by the schema timeout.
    pub fn bind(spec: PendingDecisionSpec, now_ms: u64) -> Result<Self, BindError> {
        spec.request.validate()?;
        spec.binding.validate()?;
        if spec.request.tool != spec.binding.tool {
            return Err(BindError::InvalidRequest);
        }
        if !spec.binding.provider.is_authorized() {
            return Err(BindError::ProviderUnauthorized);
        }
        if spec.evidence != EvidenceState::Sufficient {
            return Err(BindError::InsufficientEvidence);
        }
        if spec.request.context_ref.is_some() && !spec.context_access_granted {
            return Err(BindError::ContextUnavailable);
        }
        if spec.deadline_ms <= now_ms {
            return Err(BindError::Expired);
        }
        let requested_deadline = now_ms.saturating_add(spec.request.timeout_ms);
        let expires_at_ms = spec.deadline_ms.min(requested_deadline);
        if expires_at_ms <= now_ms {
            return Err(BindError::Expired);
        }
        let mut request = spec.request;
        request.timeout_ms = expires_at_ms - now_ms;
        let mut binding = spec.binding;
        binding.dependencies = canonical_dependencies(&binding.dependencies)
            .map_err(|_| BindError::InvalidDependency)?;
        Ok(Self {
            request,
            binding,
            expires_at_ms,
            settled: false,
        })
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.request.id
    }

    /// Request with `timeout_ms` set to the effective remaining timeout at
    /// binding time. Callers sending later may use [`Self::remaining_timeout_ms`].
    #[must_use]
    pub fn request(&self) -> &DecisionRequest {
        &self.request
    }

    #[must_use]
    pub fn binding(&self) -> &DecisionBinding {
        &self.binding
    }

    #[must_use]
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.settled
    }

    #[must_use]
    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }

    /// Remaining timeout at `now_ms`, or `None` once expired. Always at most
    /// [`MAX_TIMEOUT_MS`].
    #[must_use]
    pub fn remaining_timeout_ms(&self, now_ms: u64) -> Option<u64> {
        self.expires_at_ms
            .checked_sub(now_ms)
            .filter(|remaining| *remaining > 0)
    }

    fn check_current(&self, current: &CurrentState) -> Result<(), DenialReason> {
        if current.initiator_revoked {
            return Err(DenialReason::InitiatorRevoked);
        }
        if current.provider_revoked {
            return Err(DenialReason::ProviderRevoked);
        }
        if current.cancelled {
            return Err(DenialReason::Cancelled);
        }
        if current.disconnected {
            return Err(DenialReason::Disconnected);
        }
        if current.evidence != EvidenceState::Sufficient {
            return Err(DenialReason::InsufficientEvidence);
        }
        if self.request.context_ref.is_some() && !current.context_access_granted {
            return Err(DenialReason::ContextUnavailable);
        }
        if !current.budget_available {
            return Err(DenialReason::BudgetUnavailable);
        }
        if let Some(reason) = self.binding.first_change(&current.binding) {
            return Err(reason);
        }
        Ok(())
    }

    /// Validates the reply, expiry and all live dependencies, then settles the
    /// pending binding. An `allow` atomically consumes the binding and returns
    /// a non-cloneable [`DispatchAuthorization`]; every failure settles as a
    /// denial and can never be retried into an allow.
    pub fn resolve(
        &mut self,
        now_ms: u64,
        reply: &DecisionReply,
        current: &CurrentState,
    ) -> GateOutcome {
        if self.settled {
            return GateOutcome::Deny(engine_denied(
                &self.request.id,
                DenialReason::AlreadySettled,
            ));
        }
        self.settled = true;
        if now_ms >= self.expires_at_ms {
            return GateOutcome::Deny(engine_denied(&self.request.id, DenialReason::Expired));
        }
        if reply.id() != self.request.id {
            return GateOutcome::Deny(engine_denied(&self.request.id, DenialReason::WrongId));
        }
        if let Err(reason) = self.check_current(current) {
            return GateOutcome::Deny(engine_denied(&self.request.id, reason));
        }
        match reply.decision() {
            DecisionValue::Deny => {
                let reason = SafeReason::with_detail(
                    OutcomeReason::Denied(DenialReason::ProviderDenied),
                    reply.reason(),
                );
                GateOutcome::Deny(DecisionRecord {
                    decision_id: self.request.id.clone(),
                    source: DecisionSource::Provider,
                    outcome: DecisionOutcome::Denied,
                    reason,
                })
            }
            DecisionValue::Allow => {
                let reason =
                    SafeReason::with_detail(OutcomeReason::AllowedProvider, reply.reason());
                GateOutcome::Allow(DispatchAuthorization {
                    record: DecisionRecord {
                        decision_id: self.request.id.clone(),
                        source: DecisionSource::Provider,
                        outcome: DecisionOutcome::Allowed,
                        reason,
                    },
                })
            }
        }
    }

    /// Settles the pending binding as an engine denial for timeout,
    /// cancellation, disconnect, revocation or malformed reply handling.
    pub fn abort(&mut self, reason: DenialReason) -> DecisionRecord {
        if self.settled {
            return engine_denied(&self.request.id, DenialReason::AlreadySettled);
        }
        self.settled = true;
        engine_denied(&self.request.id, reason)
    }
}

/// Proof that one pending decision was allowed and consumed at most once.
/// Intentionally not `Clone` or `Copy`.
#[derive(Debug, Eq, PartialEq)]
pub struct DispatchAuthorization {
    record: DecisionRecord,
}

impl DispatchAuthorization {
    #[must_use]
    pub fn record(&self) -> &DecisionRecord {
        &self.record
    }

    #[must_use]
    pub fn into_record(self) -> DecisionRecord {
        self.record
    }

    #[must_use]
    pub fn decision_id(&self) -> &str {
        &self.record.decision_id
    }
}

/// Result of resolving or aborting a pending decision.
#[derive(Debug)]
pub enum GateOutcome {
    Allow(DispatchAuthorization),
    Deny(DecisionRecord),
}

impl GateOutcome {
    #[must_use]
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow(_))
    }

    #[must_use]
    pub fn record(&self) -> &DecisionRecord {
        match self {
            Self::Allow(authorization) => authorization.record(),
            Self::Deny(record) => record,
        }
    }

    #[must_use]
    pub fn into_record(self) -> DecisionRecord {
        match self {
            Self::Allow(authorization) => authorization.into_record(),
            Self::Deny(record) => record,
        }
    }
}

/// Bounded collection of pending one-shot bindings. IDs are engine-generated,
/// unique and single-use; active duplicates, capacity exhaustion and unknown
/// replies fail closed without evicting or settling unrelated work.
#[derive(Debug, Default)]
pub struct DecisionGate {
    pending: HashMap<String, PendingDecision>,
}

impl DecisionGate {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    #[must_use]
    pub fn pending(&self, id: &str) -> Option<&PendingDecision> {
        self.pending.get(id)
    }

    /// Binds and stores one pending decision, returning the schema request
    /// with its effective remaining timeout.
    pub fn bind(
        &mut self,
        spec: PendingDecisionSpec,
        now_ms: u64,
    ) -> Result<DecisionRequest, BindError> {
        if self.pending.len() >= MAX_PENDING {
            return Err(BindError::Capacity);
        }
        let decision = PendingDecision::bind(spec, now_ms)?;
        if self.pending.contains_key(decision.id()) {
            return Err(BindError::DuplicateId);
        }
        let id = decision.id().to_owned();
        let request = decision.request().clone();
        self.pending.insert(id, decision);
        Ok(request)
    }

    /// Resolves the pending decision named by the reply ID. An unknown or
    /// already-settled ID is a safe stale denial and leaves other pending
    /// decisions untouched.
    pub fn resolve(
        &mut self,
        now_ms: u64,
        reply: &DecisionReply,
        current: &CurrentState,
    ) -> GateOutcome {
        let Some(mut pending) = self.pending.remove(reply.id()) else {
            return GateOutcome::Deny(engine_denied(reply.id(), DenialReason::Stale));
        };
        pending.resolve(now_ms, reply, current)
    }

    /// Settles a pending decision as an engine denial. Returns `None` when no
    /// matching pending decision exists.
    pub fn abort(&mut self, id: &str, reason: DenialReason) -> Option<DecisionRecord> {
        let mut pending = self.pending.remove(id)?;
        Some(pending.abort(reason))
    }
}

fn is_dangerous_format(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
    )
}

fn sanitize_reason_token(token: &str) -> String {
    if token == "[path]" || token == "[redacted]" {
        return token.to_owned();
    }
    let lower = token.to_ascii_lowercase();
    if token.contains('/') || token.contains('\\') || token.starts_with('~') {
        return "[path]".into();
    }
    const MARKERS: &[&str] = &[
        "token",
        "bearer",
        "password",
        "passwd",
        "secret",
        "api_key",
        "apikey",
        "authorization",
        "credential",
        "cookie",
        "private_key",
        "privatekey",
    ];
    const PREFIXES: &[&str] = &["sk-", "ghp_", "gho_", "xoxb-", "xoxp-", "akia"];
    let marker = MARKERS.iter().any(|marker| lower.contains(marker));
    let prefix = PREFIXES.iter().any(|prefix| lower.starts_with(prefix));
    let long_key = token.len() >= 24
        && token.chars().any(|character| character.is_ascii_digit())
        && token
            .chars()
            .any(|character| character.is_ascii_alphabetic())
        && token.chars().all(|character| {
            character.is_ascii_alphanumeric()
                || matches!(character, '_' | '-' | '.' | '=' | '+' | '/')
        });
    if marker || prefix || long_key {
        "[redacted]".into()
    } else {
        token.to_owned()
    }
}

fn truncate_chars(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        text
    } else {
        text.chars().take(max).collect()
    }
}

/// Conservative, bounded redaction of untrusted provider reason text:
/// strips controls/format overrides, collapses whitespace, replaces path and
/// secret-shaped tokens, and caps at [`MAX_REASON_CHARS`]. This is a marker
/// net, not proof that arbitrary prose contains no sensitive information.
fn redact_reason(raw: &str) -> String {
    let bounded: String = raw.chars().take(MAX_REASON_CHARS).collect();
    let mut words = Vec::new();
    let mut current = String::new();
    for character in bounded.chars() {
        if character.is_control() || character.is_whitespace() || is_dangerous_format(character) {
            if !current.is_empty() {
                words.push(sanitize_reason_token(&current));
                current.clear();
            }
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        words.push(sanitize_reason_token(&current));
    }
    let joined = words.join(" ");
    truncate_chars(joined.trim().to_owned(), MAX_REASON_CHARS)
}

#[cfg(test)]
mod tests;
