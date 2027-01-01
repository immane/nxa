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
mod tests {
    use super::*;

    fn authority() -> AuthorityContext {
        AuthorityContext {
            principal: "principal-1".into(),
            installation: "install-1".into(),
            connection: "conn-1".into(),
            epoch: 1,
            grant_generation: 4,
            project: "project-1".into(),
            budget_owner: "owner-1".into(),
        }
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

    fn binding() -> DecisionBinding {
        DecisionBinding {
            initiator: authority(),
            provider: provider(),
            session: "session-1".into(),
            run: "run-1".into(),
            call: "call-1".into(),
            tool: "host_exec".into(),
            tool_revision: "rev-1".into(),
            arguments_digest: normalized_arguments_digest(br#"{"argv":["true"]}"#),
            scope: "project-read".into(),
            policy_revision: 7,
            operation: "tool.execute".into(),
            dependencies: vec![
                DependencyBinding {
                    kind: "policy".into(),
                    id: "default".into(),
                    revision: "rev-7".into(),
                },
                DependencyBinding {
                    kind: "parent".into(),
                    id: "grant-1".into(),
                    revision: "rev-2".into(),
                },
            ],
        }
    }

    fn request(id: &str) -> DecisionRequest {
        DecisionRequest {
            id: id.into(),
            tool: "host_exec".into(),
            action: ToolAction::Execute,
            resources: vec!["workspace-1".into()],
            effects: vec![
                DecisionEffect::Process,
                DecisionEffect::Read,
                DecisionEffect::Write,
            ],
            context_ref: None,
            preview: "Run tests".into(),
            timeout_ms: 5_000,
        }
    }

    fn facts() -> PolicyFacts {
        PolicyFacts {
            hard_denied: false,
            read_only: false,
            action: ToolAction::Mutate,
            approval_required: true,
            approval_policy: ApprovalPolicy::External,
            operator_available: true,
            human_only: false,
            externally_delegated: true,
            provider: ProviderReadiness::Available,
        }
    }

    fn new_pending(now_ms: u64) -> PendingDecision {
        PendingDecision::bind(
            PendingDecisionSpec::new(request("d1"), binding(), now_ms + 10_000),
            now_ms,
        )
        .expect("valid pending binding")
    }

    fn allow() -> DecisionReply {
        DecisionReply::new("d1", DecisionValue::Allow, None).expect("valid reply")
    }

    #[test]
    fn policy_routing_follows_first_matching_candidate_row() {
        let mut case = facts();
        case.hard_denied = true;
        case.read_only = true;
        case.action = ToolAction::Read;
        case.approval_required = false;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::HardDenied)
        );

        let mut case = facts();
        case.read_only = true;
        case.action = ToolAction::Mutate;
        case.approval_required = false;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::ReadOnly)
        );

        let mut case = facts();
        case.read_only = true;
        case.action = ToolAction::Read;
        case.approval_required = true;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::ReadOnly)
        );

        let mut case = facts();
        case.read_only = true;
        case.action = ToolAction::Unknown;
        case.approval_required = false;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::ReadOnly)
        );

        let mut case = facts();
        case.read_only = true;
        case.action = ToolAction::Read;
        case.approval_required = false;
        assert_eq!(route_policy(&case), PolicyRoute::Proceed);

        let mut case = facts();
        case.approval_required = false;
        case.approval_policy = ApprovalPolicy::Deny;
        assert_eq!(route_policy(&case), PolicyRoute::Proceed);

        let mut case = facts();
        case.approval_policy = ApprovalPolicy::Deny;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::PolicyDeny)
        );

        let mut case = facts();
        case.approval_policy = ApprovalPolicy::Manual;
        case.operator_available = false;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::OperatorUnavailable)
        );
        case.operator_available = true;
        assert_eq!(route_policy(&case), PolicyRoute::AskOperator);

        let mut case = facts();
        assert_eq!(route_policy(&case), PolicyRoute::AskDecisionProvider);
        case.human_only = true;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::HumanOnly)
        );
        case.human_only = false;
        case.externally_delegated = false;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::NotDelegated)
        );
        case.externally_delegated = true;
        case.provider = ProviderReadiness::Unauthorized;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::ProviderUnauthorized)
        );
        case.provider = ProviderReadiness::Unavailable;
        assert_eq!(
            route_policy(&case),
            PolicyRoute::Deny(DenialReason::ProviderUnavailable)
        );
    }

    #[test]
    fn binding_clamps_timeout_deadline_and_validates_provider_and_evidence() {
        let now = 100;
        let pending = PendingDecision::bind(
            PendingDecisionSpec::new(request("d1"), binding(), 1_000),
            now,
        )
        .expect("valid binding");
        assert_eq!(pending.expires_at_ms(), 1_000);
        assert_eq!(pending.request().timeout_ms, 900);
        assert_eq!(pending.remaining_timeout_ms(999), Some(1));
        assert_eq!(pending.remaining_timeout_ms(1_000), None);
        assert!(pending.is_expired(1_000));

        let mut bad = request("d2");
        bad.timeout_ms = MAX_TIMEOUT_MS + 1;
        assert_eq!(
            PendingDecision::bind(PendingDecisionSpec::new(bad, binding(), now + 1_000), now,)
                .unwrap_err(),
            BindError::InvalidRequest
        );

        let mut spec = PendingDecisionSpec::new(request("d3"), binding(), now + 10);
        spec.request.timeout_ms = MAX_TIMEOUT_MS;
        let capped = PendingDecision::bind(spec, now).expect("valid");
        assert_eq!(capped.request().timeout_ms, 10);
        assert_eq!(capped.expires_at_ms(), now + 10);

        assert_eq!(
            PendingDecision::bind(PendingDecisionSpec::new(request("d4"), binding(), now), now,)
                .unwrap_err(),
            BindError::Expired
        );

        let mut spec = PendingDecisionSpec::new(request("d5"), binding(), now + 10);
        spec.evidence = EvidenceState::Insufficient;
        assert_eq!(
            PendingDecision::bind(spec, now).unwrap_err(),
            BindError::InsufficientEvidence
        );

        let mut spec = PendingDecisionSpec::new(
            DecisionRequest {
                context_ref: Some("ctx-1".into()),
                ..request("d6")
            },
            binding(),
            now + 10,
        );
        assert_eq!(
            PendingDecision::bind(spec.clone(), now).unwrap_err(),
            BindError::ContextUnavailable
        );
        spec.context_access_granted = true;
        assert!(PendingDecision::bind(spec, now).is_ok());

        let mut unauthorized = binding();
        unauthorized.provider.designated = false;
        assert_eq!(
            PendingDecision::bind(
                PendingDecisionSpec::new(request("d7"), unauthorized, now + 10),
                now,
            )
            .unwrap_err(),
            BindError::ProviderUnauthorized
        );
    }

    #[test]
    fn request_validation_enforces_closed_schema_bounds_and_output_shape() {
        let invalid_requests: &[fn(&mut DecisionRequest)] = &[
            |r| r.id = "/private/file".into(),
            |r| r.tool = "bad tool".into(),
            |r| r.resources = vec!["/private/file".into()],
            |r| r.resources = vec!["r1".into(), "r1".into()],
            |r| {
                r.resources = (0..=MAX_RESOURCES)
                    .map(|index| format!("r{index}"))
                    .collect();
            },
            |r| r.effects = Vec::new(),
            |r| r.effects = vec![DecisionEffect::Read, DecisionEffect::Read],
            |r| r.context_ref = Some("bad/ctx".into()),
            |r| r.preview = String::new(),
            |r| r.preview = "x".repeat(MAX_PREVIEW_CHARS + 1),
            |r| r.timeout_ms = 0,
        ];
        for mutate in invalid_requests {
            let mut bad = request("d1");
            mutate(&mut bad);
            assert_eq!(
                PendingDecision::bind(PendingDecisionSpec::new(bad, binding(), 1_000), 0,)
                    .unwrap_err(),
                BindError::InvalidRequest
            );
        }

        let mut mismatch = binding();
        mismatch.tool = "host_read".into();
        assert_eq!(
            PendingDecision::bind(PendingDecisionSpec::new(request("d1"), mismatch, 1_000), 0,)
                .unwrap_err(),
            BindError::InvalidRequest
        );

        let value = request("d1").to_json();
        assert_eq!(value["id"], "d1");
        assert_eq!(value["action"], "execute");
        assert_eq!(value["timeout_ms"], 5_000);
        assert_eq!(value["effects"][0], "process");
        assert!(value.get("context_ref").is_none());

        let with_context = DecisionRequest {
            context_ref: Some("ctx-1".into()),
            ..request("d1")
        };
        assert_eq!(with_context.to_json()["context_ref"], "ctx-1");
    }

    #[test]
    fn dependencies_are_canonical_and_invalid_duplicates_are_rejected() {
        let mut first = binding();
        first.dependencies = vec![
            DependencyBinding {
                kind: "tool".into(),
                id: "host_exec".into(),
                revision: "rev-3".into(),
            },
            DependencyBinding {
                kind: "policy".into(),
                id: "default".into(),
                revision: "rev-7".into(),
            },
        ];
        let mut second = binding();
        second.dependencies = first.dependencies.iter().rev().cloned().collect();
        let one = PendingDecision::bind(PendingDecisionSpec::new(request("d1"), first, 100), 0)
            .expect("valid");
        let two = PendingDecision::bind(PendingDecisionSpec::new(request("d2"), second, 100), 0)
            .expect("valid");
        assert_eq!(one.binding().dependencies, two.binding().dependencies);

        let mut duplicate = binding();
        duplicate.dependencies.push(DependencyBinding {
            kind: "policy".into(),
            id: "default".into(),
            revision: "rev-8".into(),
        });
        assert_eq!(
            PendingDecision::bind(PendingDecisionSpec::new(request("d3"), duplicate, 100), 0,)
                .unwrap_err(),
            BindError::InvalidDependency
        );
    }

    #[test]
    fn valid_allow_is_one_shot_and_second_resolution_denies() {
        let mut pending = new_pending(100);
        let outcome = pending.resolve(200, &allow(), &CurrentState::healthy(binding()));
        let GateOutcome::Allow(authorization) = outcome else {
            panic!("allow authorizes once");
        };
        assert_eq!(authorization.decision_id(), "d1");
        assert_eq!(authorization.record().source, DecisionSource::Provider);
        assert_eq!(authorization.record().outcome, DecisionOutcome::Allowed);
        assert_eq!(
            authorization.record().reason.code(),
            OutcomeReason::AllowedProvider
        );
        assert!(pending.is_settled());

        let second = pending.resolve(201, &allow(), &CurrentState::healthy(binding()));
        let GateOutcome::Deny(record) = second else {
            panic!("second resolution must deny");
        };
        assert_eq!(record.outcome, DecisionOutcome::Denied);
        assert_eq!(record.source, DecisionSource::Engine);
        assert_eq!(
            record.reason.code(),
            OutcomeReason::Denied(DenialReason::AlreadySettled)
        );
    }

    #[test]
    fn provider_deny_and_unsafe_reason_are_redacted_and_settle() {
        let mut pending = new_pending(100);
        let reply = DecisionReply::new(
            "d1",
            DecisionValue::Deny,
            Some("Denied \u{1b}[31m /private/key token=abc123 ghp_1234567890secret "),
        )
        .expect("bounded reply");
        let detail = reply.reason().expect("redacted detail");
        assert!(!detail.contains('\u{1b}'));
        assert!(!detail.contains("/private"));
        assert!(!detail.contains("token"));
        assert!(!detail.contains("ghp_"));
        assert!(detail.contains("[path]"));
        assert!(detail.contains("[redacted]"));

        let outcome = pending.resolve(200, &reply, &CurrentState::healthy(binding()));
        let GateOutcome::Deny(record) = outcome else {
            panic!("provider deny must deny");
        };
        assert_eq!(record.source, DecisionSource::Provider);
        assert_eq!(record.outcome, DecisionOutcome::Denied);
        assert_eq!(
            record.reason.code(),
            OutcomeReason::Denied(DenialReason::ProviderDenied)
        );
        assert_eq!(record.reason.detail(), Some(detail));

        let retry = pending.resolve(201, &allow(), &CurrentState::healthy(binding()));
        assert!(!retry.is_allowed());

        let long = "a".repeat(MAX_REASON_CHARS + 1);
        assert_eq!(
            DecisionReply::new("d1", DecisionValue::Allow, Some(&long)).unwrap_err(),
            ReplyError::InvalidReason
        );
        assert_eq!(
            DecisionReply::new("d1", DecisionValue::Allow, Some("")).unwrap_err(),
            ReplyError::InvalidReason
        );
    }

    #[test]
    fn safe_reason_redacts_controls_bidi_paths_secrets_and_caps_length() {
        let reason = SafeReason::with_detail(
            OutcomeReason::Denied(DenialReason::ProviderDenied),
            Some("ok\u{202e}\n/secret/file sk-abcdef123456 password:hunter2"),
        );
        let detail = reason.detail().expect("detail");
        assert!(!detail.contains('\u{202e}'));
        assert!(!detail.contains('\n'));
        assert!(!detail.contains("/secret"));
        assert!(!detail.contains("sk-"));
        assert!(!detail.contains("hunter2"));
        assert_eq!(
            reason.code(),
            OutcomeReason::Denied(DenialReason::ProviderDenied)
        );

        let capped = SafeReason::with_detail(
            OutcomeReason::Denied(DenialReason::ProviderDenied),
            Some(&"word ".repeat(200)),
        );
        assert!(capped.detail().unwrap().chars().count() <= MAX_REASON_CHARS);
        assert_eq!(
            super::redact_reason("[path] [redacted]"),
            "[path] [redacted]",
            "redaction is idempotent for already-redacted tokens"
        );
    }

    #[test]
    fn reply_json_parsing_is_closed_and_validates_bounds() {
        let allow = DecisionReply::parse_json(br#"{"id":"d1","decision":"allow","reason":"safe"}"#)
            .expect("valid");
        assert_eq!(allow.id(), "d1");
        assert_eq!(allow.decision(), DecisionValue::Allow);
        assert_eq!(allow.reason(), Some("safe"));

        let deny = DecisionReply::parse_json(br#"{"id":"d2","decision":"deny"}"#).expect("valid");
        assert_eq!(deny.decision(), DecisionValue::Deny);
        assert_eq!(deny.reason(), None);

        for (bytes, error) in [
            (
                br#"{"id":"d1","id":"d1","decision":"allow"}"#.as_slice(),
                ReplyError::Malformed,
            ),
            (
                br#"{"id":"d1","decision":"allow","extra":true}"#.as_slice(),
                ReplyError::UnknownField,
            ),
            (
                br#"{"id":"d1","decision":"allow-session"}"#.as_slice(),
                ReplyError::InvalidDecision,
            ),
            (
                br#"{"id":"/private","decision":"allow"}"#.as_slice(),
                ReplyError::InvalidId,
            ),
            (
                br#"{"id":"d1","decision":"allow","reason":""}"#.as_slice(),
                ReplyError::InvalidReason,
            ),
            (
                br#"{"id":"d1","decision":"allow","reason":3}"#.as_slice(),
                ReplyError::InvalidReason,
            ),
            (
                br#"{"id":"d1","decision":"allow"} trailing"#.as_slice(),
                ReplyError::Malformed,
            ),
            (br#"[]"#.as_slice(), ReplyError::Malformed),
            (b"\xff", ReplyError::Malformed),
        ] {
            assert_eq!(DecisionReply::parse_json(bytes).unwrap_err(), error);
        }
        let escaped = DecisionReply::parse_json(br#"{"id":"d1","decision":"deny","reason":"why"}"#)
            .expect("valid");
        assert_eq!(escaped.reason(), Some("why"));
        assert_eq!(ReplyError::InvalidId.denial_reason(), DenialReason::WrongId);
        assert_eq!(
            ReplyError::UnknownField.denial_reason(),
            DenialReason::MalformedReply
        );
    }

    #[test]
    fn expiry_wrong_id_and_malformed_reply_fail_closed() {
        let mut pending = new_pending(100);
        let outcome = pending.resolve(5_100, &allow(), &CurrentState::healthy(binding()));
        assert_eq!(
            outcome.record().reason.code(),
            OutcomeReason::Denied(DenialReason::Expired)
        );

        let mut pending = new_pending(100);
        let wrong = DecisionReply::new("d2", DecisionValue::Allow, None).expect("valid");
        let outcome = pending.resolve(200, &wrong, &CurrentState::healthy(binding()));
        assert!(!outcome.is_allowed());
        assert_eq!(
            outcome.record().reason.code(),
            OutcomeReason::Denied(DenialReason::WrongId)
        );

        let malformed =
            DecisionReply::parse_json(br#"{"id":"d1","decision":"allow","extra":1}"#).unwrap_err();
        let record =
            DecisionRecord::denied("d1", DecisionSource::Engine, malformed.denial_reason());
        assert_eq!(
            record.reason.code(),
            OutcomeReason::Denied(DenialReason::MalformedReply)
        );
    }

    #[test]
    fn changed_dependencies_each_deny_without_dispatch() {
        let base = binding();
        type DecisionMutation = Box<dyn Fn(&mut DecisionBinding)>;
        let cases: Vec<(DecisionMutation, DenialReason)> = vec![
            (
                Box::new(|b| b.initiator.epoch += 1),
                DenialReason::ChangedAuthority,
            ),
            (
                Box::new(|b| b.initiator.project = "project-2".into()),
                DenialReason::ChangedProject,
            ),
            (
                Box::new(|b| b.initiator.budget_owner = "owner-2".into()),
                DenialReason::ChangedBudgetOwner,
            ),
            (
                Box::new(|b| b.provider.epoch += 1),
                DenialReason::ChangedProvider,
            ),
            (
                Box::new(|b| b.provider.capability_granted = false),
                DenialReason::ProviderUnauthorized,
            ),
            (
                Box::new(|b| b.session = "session-2".into()),
                DenialReason::ChangedSession,
            ),
            (
                Box::new(|b| b.run = "run-2".into()),
                DenialReason::ChangedRun,
            ),
            (
                Box::new(|b| b.call = "call-2".into()),
                DenialReason::ChangedCall,
            ),
            (
                Box::new(|b| b.tool_revision = "rev-2".into()),
                DenialReason::ChangedTool,
            ),
            (
                Box::new(|b| b.arguments_digest = normalized_arguments_digest(b"changed")),
                DenialReason::ChangedArguments,
            ),
            (
                Box::new(|b| b.scope = "other-scope".into()),
                DenialReason::ChangedScope,
            ),
            (
                Box::new(|b| b.policy_revision += 1),
                DenialReason::ChangedPolicy,
            ),
            (
                Box::new(|b| b.operation = "tool.other".into()),
                DenialReason::ChangedOperation,
            ),
            (
                Box::new(|b| b.dependencies[0].revision = "rev-99".into()),
                DenialReason::ChangedDependencies,
            ),
        ];
        for (mutate, expected) in cases {
            let mut changed = base.clone();
            mutate(&mut changed);
            let mut pending = new_pending(100);
            let outcome = pending.resolve(200, &allow(), &CurrentState::healthy(changed));
            let GateOutcome::Deny(record) = outcome else {
                panic!("changed dependency must deny: {expected}");
            };
            assert_eq!(
                record.reason.code(),
                OutcomeReason::Denied(expected),
                "expected {expected}"
            );
            assert_eq!(record.source, DecisionSource::Engine);
        }
    }

    #[test]
    fn revocation_cancellation_disconnect_evidence_context_and_budget_deny() {
        let base = binding();
        type StateMutation = Box<dyn Fn(&mut CurrentState)>;
        let cases: Vec<(StateMutation, DenialReason)> = vec![
            (
                Box::new(|s| s.initiator_revoked = true),
                DenialReason::InitiatorRevoked,
            ),
            (
                Box::new(|s| s.provider_revoked = true),
                DenialReason::ProviderRevoked,
            ),
            (Box::new(|s| s.cancelled = true), DenialReason::Cancelled),
            (
                Box::new(|s| s.disconnected = true),
                DenialReason::Disconnected,
            ),
            (
                Box::new(|s| s.evidence = EvidenceState::Insufficient),
                DenialReason::InsufficientEvidence,
            ),
            (
                Box::new(|s| s.budget_available = false),
                DenialReason::BudgetUnavailable,
            ),
        ];
        for (mutate, expected) in cases {
            let mut current = CurrentState::healthy(base.clone());
            mutate(&mut current);
            let mut pending = new_pending(100);
            let outcome = pending.resolve(200, &allow(), &current);
            let GateOutcome::Deny(record) = outcome else {
                panic!("must deny: {expected}");
            };
            assert_eq!(record.reason.code(), OutcomeReason::Denied(expected));
        }

        let mut context_request = request("d1");
        context_request.context_ref = Some("ctx-1".into());
        let mut spec = PendingDecisionSpec::new(context_request, base.clone(), 10_000);
        spec.context_access_granted = true;
        let mut pending = PendingDecision::bind(spec, 100).expect("valid");
        let mut current = CurrentState::healthy(base);
        current.context_access_granted = false;
        let outcome = pending.resolve(200, &allow(), &current);
        assert_eq!(
            outcome.record().reason.code(),
            OutcomeReason::Denied(DenialReason::ContextUnavailable)
        );

        let mut pending = new_pending(100);
        let mut current = CurrentState::healthy(binding());
        current.initiator_revoked = true;
        let outcome = pending.resolve(200, &allow(), &current);
        assert!(!outcome.is_allowed());
    }

    #[test]
    fn abort_settles_as_engine_denial_once() {
        let mut pending = new_pending(100);
        let record = pending.abort(DenialReason::Cancelled);
        assert_eq!(record.source, DecisionSource::Engine);
        assert_eq!(record.outcome, DecisionOutcome::Denied);
        assert_eq!(
            record.reason.code(),
            OutcomeReason::Denied(DenialReason::Cancelled)
        );
        assert_eq!(
            pending.abort(DenialReason::Disconnected).reason.code(),
            OutcomeReason::Denied(DenialReason::AlreadySettled)
        );
    }

    #[test]
    fn gate_enforces_unique_active_ids_resolves_by_id_and_bounds_capacity() {
        let mut gate = DecisionGate::new();
        let bound_request = gate
            .bind(
                PendingDecisionSpec::new(request("d1"), binding(), 10_000),
                100,
            )
            .expect("binds");
        assert_eq!(bound_request.timeout_ms, 5_000);
        assert_eq!(gate.len(), 1);

        assert_eq!(
            gate.bind(
                PendingDecisionSpec::new(request("d1"), binding(), 10_000),
                100,
            )
            .unwrap_err(),
            BindError::DuplicateId
        );

        let stale = DecisionReply::new("unknown", DecisionValue::Allow, None).expect("valid");
        let outcome = gate.resolve(200, &stale, &CurrentState::healthy(binding()));
        assert_eq!(
            outcome.record().reason.code(),
            OutcomeReason::Denied(DenialReason::Stale)
        );
        assert_eq!(gate.len(), 1, "unrelated pending binding remains");

        let outcome = gate.resolve(200, &allow(), &CurrentState::healthy(binding()));
        assert!(outcome.is_allowed());
        assert!(gate.is_empty());

        let duplicate = gate.resolve(201, &allow(), &CurrentState::healthy(binding()));
        assert_eq!(
            duplicate.record().reason.code(),
            OutcomeReason::Denied(DenialReason::Stale)
        );

        for index in 1..=MAX_PENDING {
            gate.bind(
                PendingDecisionSpec::new(request(&format!("p{index}")), binding(), 10_000),
                100,
            )
            .expect("capacity available");
        }
        assert_eq!(
            gate.bind(
                PendingDecisionSpec::new(request("overflow"), binding(), 10_000),
                100,
            )
            .unwrap_err(),
            BindError::Capacity
        );
        let aborted = gate
            .abort("p1", DenialReason::ProviderRevoked)
            .expect("pending removed");
        assert_eq!(
            aborted.reason.code(),
            OutcomeReason::Denied(DenialReason::ProviderRevoked)
        );
        assert!(gate.abort("missing", DenialReason::Disconnected).is_none());
    }

    #[test]
    fn provider_readiness_and_bind_errors_are_safe() {
        let mut provider = provider();
        assert_eq!(provider.readiness(true), ProviderReadiness::Available);
        assert_eq!(provider.readiness(false), ProviderReadiness::Unavailable);
        provider.capability_granted = false;
        assert_eq!(provider.readiness(true), ProviderReadiness::Unauthorized);
        assert!(!provider.is_authorized());

        for error in [
            BindError::InvalidRequest,
            BindError::InvalidBinding,
            BindError::InvalidDependency,
            BindError::ProviderUnauthorized,
            BindError::InsufficientEvidence,
            BindError::ContextUnavailable,
            BindError::Expired,
            BindError::DuplicateId,
            BindError::Capacity,
        ] {
            let reason = error.safe_reason();
            assert_eq!(reason.detail(), None);
            assert!(matches!(reason.code(), OutcomeReason::Denied(_)));
        }
        assert_eq!(
            BindError::InsufficientEvidence.denial_reason(),
            DenialReason::InsufficientEvidence
        );
    }

    #[test]
    fn allowed_record_constructor_exposes_only_safe_codes() {
        for (source, expected) in [
            (DecisionSource::Policy, OutcomeReason::AllowedDirect),
            (DecisionSource::Operator, OutcomeReason::AllowedOperator),
            (DecisionSource::Provider, OutcomeReason::AllowedProvider),
            (DecisionSource::Engine, OutcomeReason::AllowedDirect),
        ] {
            let record = DecisionRecord::allowed("d1", source);
            assert_eq!(record.source, source);
            assert_eq!(record.outcome, DecisionOutcome::Allowed);
            assert_eq!(record.reason.code(), expected);
            assert_eq!(record.reason.detail(), None);
        }
        let record = DecisionRecord::denied("d1", DecisionSource::Policy, DenialReason::HardDenied);
        assert_eq!(record.reason.code().as_str(), "hard-denied");
        assert_eq!(OutcomeReason::AllowedProvider.as_str(), "allowed-provider");
        assert_eq!(DenialReason::AlreadySettled.to_string(), "already-settled");
    }
}
