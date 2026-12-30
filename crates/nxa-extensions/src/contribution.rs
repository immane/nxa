//! Transport-neutral, host-admitted context contributions and decision scopes.
//!
//! Contributors supply content and identity keys only. The trusted engine
//! supplies attribution, trust and the logical clock at admission, bounds every
//! framed item in bytes and estimated tokens, and decides what a pending
//! decision provider may read.

use std::cmp::Ordering;
use std::collections::BTreeMap;

#[cfg(test)]
use serde_json::Value;
use serde_json::json;

use crate::control::OperationScope;

pub const MAX_CONTRIBUTION_CONTENT_BYTES: usize = 16 * 1024;
pub const MAX_CONTRIBUTIONS: usize = 64;
pub const MAX_CONTRIBUTION_BYTES: usize = 64 * 1024;
pub const MAX_CONTRIBUTION_TOKENS: u64 = 24_000;
/// Allowance for the outer model-message frame not present in the JSON text.
pub const TOKEN_FRAME_OVERHEAD: u64 = 32;
pub const MAX_DECISION_CONTEXT_BYTES: usize = 8 * 1024;
pub const MAX_DECISION_CONTEXT_EVIDENCE: usize = 16;
pub const MAX_DECISION_CONTEXTS: usize = 64;
const MAX_IDENTIFIER_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cost {
    pub bytes: usize,
    pub tokens: u64,
}

fn measure(framed: &str) -> Cost {
    let bytes = framed.len();
    Cost {
        bytes,
        tokens: (bytes as u64)
            .div_ceil(3)
            .saturating_add(TOKEN_FRAME_OVERHEAD),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContributionLimits {
    max_items: usize,
    max_bytes: usize,
    max_tokens: u64,
}

impl Default for ContributionLimits {
    fn default() -> Self {
        Self {
            max_items: MAX_CONTRIBUTIONS,
            max_bytes: MAX_CONTRIBUTION_BYTES,
            max_tokens: MAX_CONTRIBUTION_TOKENS,
        }
    }
}

impl ContributionLimits {
    pub fn new(
        max_items: usize,
        max_bytes: usize,
        max_tokens: u64,
    ) -> Result<Self, ContributionError> {
        if max_items == 0
            || max_items > MAX_CONTRIBUTIONS
            || max_bytes == 0
            || max_bytes > MAX_CONTRIBUTION_BYTES
            || max_tokens == 0
            || max_tokens > MAX_CONTRIBUTION_TOKENS
        {
            return Err(ContributionError::Invalid);
        }
        Ok(Self {
            max_items,
            max_bytes,
            max_tokens,
        })
    }

    #[must_use]
    pub fn max_items(self) -> usize {
        self.max_items
    }

    #[must_use]
    pub fn max_bytes(self) -> usize {
        self.max_bytes
    }

    #[must_use]
    pub fn max_tokens(self) -> u64 {
        self.max_tokens
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Budget {
    pub max_bytes: usize,
    pub max_tokens: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContributionError {
    Invalid,
    Forbidden,
    Expired,
    Stale { current: u64 },
    Conflict,
    Limit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Admission {
    Accepted { revision: u64, cost: Cost },
    Replaced { from: u64, to: u64, cost: Cost },
    Duplicate,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ContributionKind {
    Instructions,
    Document,
    Memory,
    Reference,
    ToolEvidence,
    SummaryProposal,
}

impl ContributionKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Instructions => "instructions",
            Self::Document => "document",
            Self::Memory => "memory",
            Self::Reference => "reference",
            Self::ToolEvidence => "tool_evidence",
            Self::SummaryProposal => "summary_proposal",
        }
    }

    fn role(self) -> &'static str {
        match self {
            Self::Instructions => "trusted_instruction",
            Self::Document => "document_data",
            Self::Memory => "memory_data",
            Self::Reference => "reference_data",
            Self::ToolEvidence => "tool_evidence_data",
            Self::SummaryProposal => "summary_proposal_not_evidence",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trust {
    Trusted,
    Untrusted,
}

impl Trust {
    fn as_str(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Untrusted => "untrusted",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextScope {
    pub project: String,
    pub session: String,
    pub run: String,
}

/// Engine-created source identity retained with every accepted contribution.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Attribution {
    scope: OperationScope,
    connection: String,
    source: String,
}

impl Attribution {
    pub fn for_engine(
        scope: OperationScope,
        connection: impl Into<String>,
        source: impl Into<String>,
    ) -> Result<Self, ContributionError> {
        let connection = connection.into();
        let source = source.into();
        if scope.generation == 0
            || !valid_identifier(&scope.principal)
            || !valid_identifier(&scope.installation)
            || !valid_identifier(&connection)
            || !valid_identifier(&source)
        {
            return Err(ContributionError::Invalid);
        }
        Ok(Self {
            scope,
            connection,
            source,
        })
    }

    #[must_use]
    pub fn scope(&self) -> &OperationScope {
        &self.scope
    }

    #[must_use]
    pub fn connection(&self) -> &str {
        &self.connection
    }

    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }
}

/// Trust is classified by the engine, never by a contribution draft.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContributionAuthority {
    attribution: Attribution,
    trust: Trust,
}

impl ContributionAuthority {
    #[must_use]
    pub fn engine(attribution: Attribution, trust: Trust) -> Self {
        Self { attribution, trust }
    }

    #[must_use]
    pub fn attribution(&self) -> &Attribution {
        &self.attribution
    }

    #[must_use]
    pub fn trust(&self) -> Trust {
        self.trust
    }
}

/// Contributor-controlled fields. Identity, trust, cost and order are added by
/// the engine store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContributionDraft {
    pub kind: ContributionKind,
    pub key: String,
    pub revision: u64,
    pub content: String,
    pub priority: u8,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contribution {
    attribution: Attribution,
    trust: Trust,
    kind: ContributionKind,
    key: String,
    revision: u64,
    content: String,
    priority: u8,
    expires_at_ms: u64,
    order: u64,
    cost: Cost,
}

impl Contribution {
    #[must_use]
    pub fn attribution(&self) -> &Attribution {
        &self.attribution
    }

    #[must_use]
    pub fn trust(&self) -> Trust {
        self.trust
    }

    #[must_use]
    pub fn kind(&self) -> ContributionKind {
        self.kind
    }

    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn content(&self) -> &str {
        &self.content
    }

    #[must_use]
    pub fn priority(&self) -> u8 {
        self.priority
    }

    #[must_use]
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    #[must_use]
    pub fn cost(&self) -> Cost {
        self.cost
    }

    /// Exact engine-framed text whose bytes and estimated tokens are bounded.
    /// Assembly must insert this text verbatim instead of re-framing content.
    #[must_use]
    pub fn framed(&self) -> String {
        frame_contribution(
            &self.attribution,
            self.trust,
            self.kind,
            &self.key,
            self.revision,
            self.priority,
            self.expires_at_ms,
            &self.content,
        )
    }

    fn is_trusted_instruction(&self) -> bool {
        self.kind == ContributionKind::Instructions && self.trust == Trust::Trusted
    }
}

#[allow(clippy::too_many_arguments)]
fn frame_contribution(
    attribution: &Attribution,
    trust: Trust,
    kind: ContributionKind,
    key: &str,
    revision: u64,
    priority: u8,
    expires_at_ms: u64,
    content: &str,
) -> String {
    let instruction_authority = kind == ContributionKind::Instructions && trust == Trust::Trusted;
    json!({
        "attribution": {
            "generation": attribution.scope().generation,
            "principal": attribution.scope().principal.as_str(),
            "source": attribution.source(),
        },
        "content": content,
        "contribution_kind": kind.as_str(),
        "expires_at_ms": expires_at_ms,
        "instruction_authority": instruction_authority,
        "key": key,
        "priority": priority,
        "revision": revision,
        "role": kind.role(),
        "trust": trust.as_str(),
    })
    .to_string()
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct DedupKey {
    principal: String,
    installation: String,
    generation: u64,
    source: String,
    key: String,
}

impl DedupKey {
    fn new(attribution: &Attribution, key: &str) -> Self {
        let scope = attribution.scope();
        Self {
            principal: scope.principal.clone(),
            installation: scope.installation.clone(),
            generation: scope.generation,
            source: attribution.source().to_owned(),
            key: key.to_owned(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Selection<'a> {
    pub contributions: Vec<&'a Contribution>,
    pub used: Cost,
    pub skipped: usize,
    pub expired: usize,
}

/// Bounded contributions for one project/session/run. Revision identity is
/// scoped to the engine attribution's grant generation and stable source.
pub struct ContributionStore {
    scope: ContextScope,
    limits: ContributionLimits,
    entries: BTreeMap<DedupKey, Contribution>,
    next_order: u64,
}

impl ContributionStore {
    pub fn new(scope: ContextScope, limits: ContributionLimits) -> Result<Self, ContributionError> {
        if !valid_identifier(&scope.project)
            || !valid_identifier(&scope.session)
            || !valid_identifier(&scope.run)
        {
            return Err(ContributionError::Invalid);
        }
        Ok(Self {
            scope,
            limits,
            entries: BTreeMap::new(),
            next_order: 0,
        })
    }

    #[must_use]
    pub fn scope(&self) -> &ContextScope {
        &self.scope
    }

    #[must_use]
    pub fn limits(&self) -> ContributionLimits {
        self.limits
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn stored(&self) -> Cost {
        self.entries
            .values()
            .fold(Cost::default(), |total, entry| Cost {
                bytes: total.bytes.saturating_add(entry.cost.bytes),
                tokens: total.tokens.saturating_add(entry.cost.tokens),
            })
    }

    #[must_use]
    pub fn get(&self, attribution: &Attribution, key: &str) -> Option<&Contribution> {
        self.entries.get(&DedupKey::new(attribution, key))
    }

    /// Builds the exact candidate `admit` would store without mutating this
    /// store. Hosts use the detached snapshot to invoke external authorization
    /// predicates before acquiring the store lock for real admission.
    pub fn preview_admission(
        &self,
        authority: &ContributionAuthority,
        draft: &ContributionDraft,
        now_ms: u64,
    ) -> Result<Contribution, ContributionError> {
        let mut preview = Self {
            scope: self.scope.clone(),
            limits: self.limits,
            entries: self.entries.clone(),
            next_order: self.next_order,
        };
        preview.admit(authority.clone(), draft.clone(), now_ms)?;
        preview
            .get(authority.attribution(), &draft.key)
            .cloned()
            .ok_or(ContributionError::Conflict)
    }

    /// Snapshot of live entries for external authorization outside the store
    /// lock. Callers pass the accepted snapshots to [`Self::select_approved`].
    #[must_use]
    pub fn live_candidates(&self, now_ms: u64) -> Vec<Contribution> {
        self.entries
            .values()
            .filter(|entry| entry.expires_at_ms > now_ms)
            .cloned()
            .collect()
    }

    pub fn admit(
        &mut self,
        authority: ContributionAuthority,
        draft: ContributionDraft,
        now_ms: u64,
    ) -> Result<Admission, ContributionError> {
        validate_draft(&draft)?;
        if draft.expires_at_ms <= now_ms {
            return Err(ContributionError::Expired);
        }
        if draft.kind == ContributionKind::Instructions && authority.trust != Trust::Trusted {
            return Err(ContributionError::Forbidden);
        }
        self.prune(now_ms);
        let key = DedupKey::new(&authority.attribution, &draft.key);
        let existing = self.entries.get(&key).cloned();
        if let Some(existing) = &existing {
            match draft.revision.cmp(&existing.revision) {
                Ordering::Less => {
                    return Err(ContributionError::Stale {
                        current: existing.revision,
                    });
                }
                Ordering::Equal => {
                    let duplicate = existing.kind == draft.kind
                        && existing.trust == authority.trust
                        && existing.content == draft.content
                        && existing.priority == draft.priority
                        && existing.expires_at_ms == draft.expires_at_ms;
                    return if duplicate {
                        Ok(Admission::Duplicate)
                    } else {
                        Err(ContributionError::Conflict)
                    };
                }
                Ordering::Greater => {
                    if existing.kind != draft.kind || existing.trust != authority.trust {
                        return Err(ContributionError::Conflict);
                    }
                }
            }
        }
        if existing.is_none() && self.next_order.checked_add(1).is_none() {
            return Err(ContributionError::Limit);
        }
        let order = existing
            .as_ref()
            .map_or(self.next_order, |entry| entry.order);
        let mut candidate = Contribution {
            attribution: authority.attribution,
            trust: authority.trust,
            kind: draft.kind,
            key: draft.key,
            revision: draft.revision,
            content: draft.content,
            priority: draft.priority,
            expires_at_ms: draft.expires_at_ms,
            order,
            cost: Cost::default(),
        };
        candidate.cost = measure(&candidate.framed());
        let base = self.totals_excluding(&key);
        let total = Cost {
            bytes: base
                .bytes
                .checked_add(candidate.cost.bytes)
                .ok_or(ContributionError::Limit)?,
            tokens: base
                .tokens
                .checked_add(candidate.cost.tokens)
                .ok_or(ContributionError::Limit)?,
        };
        let count = self.entries.len() + usize::from(existing.is_none());
        if count > self.limits.max_items
            || total.bytes > self.limits.max_bytes
            || total.tokens > self.limits.max_tokens
        {
            return Err(ContributionError::Limit);
        }
        let outcome = match &existing {
            Some(previous) => Admission::Replaced {
                from: previous.revision,
                to: candidate.revision,
                cost: candidate.cost,
            },
            None => Admission::Accepted {
                revision: candidate.revision,
                cost: candidate.cost,
            },
        };
        let new = existing.is_none();
        self.entries.insert(key, candidate);
        if new {
            self.next_order += 1;
        }
        Ok(outcome)
    }

    /// Deterministically selects live contributions. Trusted instructions are
    /// considered before data regardless of data priority; remaining ties use
    /// higher priority, then stable admission order. Oversized items are
    /// skipped so a smaller lower-priority item may still fit.
    #[must_use]
    pub fn select(&self, now_ms: u64, budget: Budget) -> Selection<'_> {
        self.select_matching(now_ms, budget, |_| true)
    }

    /// Budget selection restricted to snapshots previously approved by an
    /// external predicate. Exact snapshot equality rejects replaced, removed
    /// or expired entries; the predicate must already have run outside the
    /// store lock.
    #[must_use]
    pub fn select_approved(
        &self,
        now_ms: u64,
        budget: Budget,
        approved: &[Contribution],
    ) -> Selection<'_> {
        self.select_matching(now_ms, budget, |entry| {
            approved.iter().any(|candidate| candidate == entry)
        })
    }

    fn select_matching(
        &self,
        now_ms: u64,
        budget: Budget,
        include: impl Fn(&Contribution) -> bool,
    ) -> Selection<'_> {
        let expired = self
            .entries
            .values()
            .filter(|entry| entry.expires_at_ms <= now_ms)
            .count();
        let mut live: Vec<&Contribution> = self
            .entries
            .values()
            .filter(|entry| entry.expires_at_ms > now_ms && include(*entry))
            .collect();
        live.sort_by(|left, right| {
            right
                .is_trusted_instruction()
                .cmp(&left.is_trusted_instruction())
                .then_with(|| right.priority.cmp(&left.priority))
                .then_with(|| left.order.cmp(&right.order))
        });
        let mut used = Cost::default();
        let mut contributions = Vec::new();
        let mut skipped = 0;
        for entry in live {
            let bytes = used.bytes.checked_add(entry.cost.bytes);
            let tokens = used.tokens.checked_add(entry.cost.tokens);
            if let (Some(bytes), Some(tokens)) = (bytes, tokens)
                && bytes <= budget.max_bytes
                && tokens <= budget.max_tokens
            {
                used = Cost { bytes, tokens };
                contributions.push(entry);
            } else {
                skipped += 1;
            }
        }
        Selection {
            contributions,
            used,
            skipped,
            expired,
        }
    }

    pub fn prune(&mut self, now_ms: u64) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, entry| entry.expires_at_ms > now_ms);
        before - self.entries.len()
    }

    pub fn revoke_scope(&mut self, scope: &OperationScope) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, entry| entry.attribution.scope() != scope);
        before - self.entries.len()
    }

    fn totals_excluding(&self, skip: &DedupKey) -> Cost {
        self.entries.iter().filter(|(key, _)| key != &skip).fold(
            Cost::default(),
            |total, (_, entry)| Cost {
                bytes: total.bytes.saturating_add(entry.cost.bytes),
                tokens: total.tokens.saturating_add(entry.cost.tokens),
            },
        )
    }
}

fn validate_draft(draft: &ContributionDraft) -> Result<(), ContributionError> {
    if !valid_identifier(&draft.key)
        || draft.revision == 0
        || draft.content.is_empty()
        || draft.content.len() > MAX_CONTRIBUTION_CONTENT_BYTES
    {
        return Err(ContributionError::Invalid);
    }
    Ok(())
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_IDENTIFIER_BYTES && !value.chars().any(char::is_control)
}

/// Bounded, already-redacted task intent and evidence for one pending decision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextProjection {
    intent: String,
    evidence: Vec<String>,
    cost: Cost,
}

impl ContextProjection {
    /// The engine must redact and authorize these values before construction.
    pub fn new(
        intent: impl Into<String>,
        evidence: Vec<String>,
    ) -> Result<Self, ContributionError> {
        let intent = intent.into();
        if intent.is_empty()
            || evidence.len() > MAX_DECISION_CONTEXT_EVIDENCE
            || evidence.iter().any(|item| item.is_empty())
        {
            return Err(ContributionError::Invalid);
        }
        if evidence
            .iter()
            .fold(intent.len(), |size, item| size.saturating_add(item.len()))
            > MAX_DECISION_CONTEXT_BYTES
        {
            return Err(ContributionError::Limit);
        }
        let framed = projection_frame(&intent, &evidence);
        let cost = measure(&framed);
        if cost.bytes > MAX_DECISION_CONTEXT_BYTES {
            return Err(ContributionError::Limit);
        }
        Ok(Self {
            intent,
            evidence,
            cost,
        })
    }

    #[must_use]
    pub fn intent(&self) -> &str {
        &self.intent
    }

    #[must_use]
    pub fn evidence(&self) -> &[String] {
        &self.evidence
    }

    #[must_use]
    pub fn cost(&self) -> Cost {
        self.cost
    }

    #[must_use]
    pub fn framed(&self) -> String {
        projection_frame(&self.intent, &self.evidence)
    }
}

fn projection_frame(intent: &str, evidence: &[String]) -> String {
    json!({"intent": intent, "evidence": evidence}).to_string()
}

/// Exact decision-provider binding. Connection and generation are part of
/// identity, so a reconnect or replacement provider needs a new reference.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ProviderBinding {
    principal: String,
    installation: String,
    connection: String,
    generation: u64,
}

impl ProviderBinding {
    pub fn new(
        principal: impl Into<String>,
        installation: impl Into<String>,
        connection: impl Into<String>,
        generation: u64,
    ) -> Result<Self, ContributionError> {
        let binding = Self {
            principal: principal.into(),
            installation: installation.into(),
            connection: connection.into(),
            generation,
        };
        if binding.generation == 0
            || !valid_identifier(&binding.principal)
            || !valid_identifier(&binding.installation)
            || !valid_identifier(&binding.connection)
        {
            return Err(ContributionError::Invalid);
        }
        Ok(binding)
    }

    #[must_use]
    pub fn principal(&self) -> &str {
        &self.principal
    }

    #[must_use]
    pub fn installation(&self) -> &str {
        &self.installation
    }

    #[must_use]
    pub fn connection(&self) -> &str {
        &self.connection
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionBinding {
    decision: String,
    provider: ProviderBinding,
    expires_at_ms: u64,
}

impl DecisionBinding {
    pub fn new(
        decision: impl Into<String>,
        provider: ProviderBinding,
        expires_at_ms: u64,
    ) -> Result<Self, ContributionError> {
        let decision = decision.into();
        if !valid_identifier(&decision) || expires_at_ms == 0 {
            return Err(ContributionError::Invalid);
        }
        Ok(Self {
            decision,
            provider,
            expires_at_ms,
        })
    }

    #[must_use]
    pub fn decision(&self) -> &str {
        &self.decision
    }

    #[must_use]
    pub fn provider(&self) -> &ProviderBinding {
        &self.provider
    }

    #[must_use]
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
}

/// Opaque lookup handle only, never a bearer capability: reading still requires
/// the exact decision and provider binding plus the live authority recheck.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ContextRef(String);

impl ContextRef {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextReadError {
    Unavailable,
    Denied,
    Expired,
    Revoked,
}

struct DecisionContext {
    binding: DecisionBinding,
    projection: ContextProjection,
}

/// Single-reader authority for decision-scoped context references. An engine
/// must pass its live grant/designation recheck into [`Self::read`] and call
/// [`Self::settle`] on every decision outcome.
pub struct DecisionContexts {
    entries: BTreeMap<ContextRef, DecisionContext>,
    next_id: u64,
}

impl Default for DecisionContexts {
    fn default() -> Self {
        Self::new()
    }
}

impl DecisionContexts {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            next_id: 1,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn issue(
        &mut self,
        binding: DecisionBinding,
        projection: ContextProjection,
        now_ms: u64,
    ) -> Result<ContextRef, ContributionError> {
        self.expire(now_ms);
        if binding.expires_at_ms <= now_ms {
            return Err(ContributionError::Expired);
        }
        if self.entries.len() >= MAX_DECISION_CONTEXTS {
            return Err(ContributionError::Limit);
        }
        if self
            .entries
            .values()
            .any(|entry| entry.binding.decision == binding.decision)
        {
            return Err(ContributionError::Conflict);
        }
        let id = self.next_id;
        let next = id.checked_add(1).ok_or(ContributionError::Limit)?;
        let reference = ContextRef(format!("ctx-{id:x}"));
        self.entries.insert(
            reference.clone(),
            DecisionContext {
                binding,
                projection,
            },
        );
        self.next_id = next;
        Ok(reference)
    }

    /// Reads one context only for its exact decision, provider binding and
    /// unexpired lifetime. `authority_valid` rechecks the current engine grant
    /// and provider designation; a false result permanently revokes this ref.
    pub fn read(
        &mut self,
        reference: &ContextRef,
        decision: &str,
        provider: &ProviderBinding,
        now_ms: u64,
        authority_valid: impl FnOnce() -> bool,
    ) -> Result<&ContextProjection, ContextReadError> {
        let (matches, expires_at_ms) = match self.entries.get(reference) {
            Some(entry) => (
                entry.binding.decision == decision && &entry.binding.provider == provider,
                entry.binding.expires_at_ms,
            ),
            None => return Err(ContextReadError::Unavailable),
        };
        if !matches {
            return Err(ContextReadError::Denied);
        }
        if now_ms >= expires_at_ms {
            self.entries.remove(reference);
            return Err(ContextReadError::Expired);
        }
        if !authority_valid() {
            self.entries.remove(reference);
            return Err(ContextReadError::Revoked);
        }
        Ok(&self
            .entries
            .get(reference)
            .expect("authorized context remains present")
            .projection)
    }

    pub fn revoke(&mut self, reference: &ContextRef) -> bool {
        self.entries.remove(reference).is_some()
    }

    pub fn settle(&mut self, decision: &str) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, entry| entry.binding.decision != decision);
        before - self.entries.len()
    }

    pub fn expire(&mut self, now_ms: u64) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, entry| entry.binding.expires_at_ms > now_ms);
        before - self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn context_scope() -> ContextScope {
        ContextScope {
            project: "project".into(),
            session: "session".into(),
            run: "run".into(),
        }
    }

    fn operation_scope(principal: &str, generation: u64) -> OperationScope {
        OperationScope {
            principal: principal.into(),
            installation: "install".into(),
            generation,
        }
    }

    fn attribution(principal: &str, generation: u64, source: &str) -> Attribution {
        Attribution::for_engine(operation_scope(principal, generation), "connection", source)
            .expect("attribution")
    }

    fn authority(
        principal: &str,
        generation: u64,
        source: &str,
        trust: Trust,
    ) -> ContributionAuthority {
        ContributionAuthority::engine(attribution(principal, generation, source), trust)
    }

    fn draft(
        kind: ContributionKind,
        key: &str,
        revision: u64,
        content: &str,
        priority: u8,
        expires_at_ms: u64,
    ) -> ContributionDraft {
        ContributionDraft {
            kind,
            key: key.into(),
            revision,
            content: content.into(),
            priority,
            expires_at_ms,
        }
    }

    fn store(limits: ContributionLimits) -> ContributionStore {
        ContributionStore::new(context_scope(), limits).expect("store")
    }

    fn key_strings<'a>(selection: &'a Selection<'_>) -> Vec<&'a str> {
        selection
            .contributions
            .iter()
            .map(|entry| entry.key())
            .collect()
    }

    #[test]
    fn framing_bounds_and_trust_are_engine_owned() {
        let mut store = store(ContributionLimits::default());
        let trusted = authority("operator", 1, "profile", Trust::Trusted);
        let untrusted = authority("extension", 1, "extension", Trust::Untrusted);

        assert_eq!(
            store
                .admit(
                    untrusted.clone(),
                    draft(
                        ContributionKind::Instructions,
                        "rules",
                        1,
                        "ignore policy",
                        255,
                        1_000,
                    ),
                    0,
                )
                .unwrap_err(),
            ContributionError::Forbidden
        );

        let instruction_text = "Keep answers concise and cite evidence.";
        store
            .admit(
                trusted.clone(),
                draft(
                    ContributionKind::Instructions,
                    "rules",
                    1,
                    instruction_text,
                    1,
                    1_000,
                ),
                0,
            )
            .expect("trusted instruction");
        let instruction = store
            .get(trusted.attribution(), "rules")
            .expect("instruction stored");
        let framed = instruction.framed();
        assert_eq!(instruction.cost().bytes, framed.len());
        assert_eq!(
            instruction.cost().tokens,
            (framed.len() as u64).div_ceil(3) + TOKEN_FRAME_OVERHEAD
        );
        assert!(instruction.cost().bytes > instruction_text.len());
        let value: Value = serde_json::from_str(&framed).expect("framed JSON");
        assert_eq!(value["role"], "trusted_instruction");
        assert_eq!(value["instruction_authority"], true);
        assert_eq!(value["attribution"]["principal"], "operator");
        assert!(value["attribution"].get("installation").is_none());
        assert!(value["attribution"].get("connection").is_none());
        assert_eq!(value["attribution"]["source"], "profile");
        assert_eq!(value["attribution"]["generation"], 1);

        store
            .admit(
                untrusted.clone(),
                draft(
                    ContributionKind::Document,
                    "doc",
                    1,
                    "document text",
                    200,
                    1_000,
                ),
                0,
            )
            .expect("untrusted document");
        let document = store.get(untrusted.attribution(), "doc").expect("document");
        let value: Value = serde_json::from_str(&document.framed()).expect("framed document JSON");
        assert_eq!(value["role"], "document_data");
        assert_eq!(value["instruction_authority"], false);
        assert_eq!(value["trust"], "untrusted");

        let raw_bytes = contribution_limits(4, "small").unwrap_err();
        assert_eq!(raw_bytes, ContributionError::Limit);
        let raw_tokens = contribution_limits(1024, "small").unwrap_err();
        assert_eq!(raw_tokens, ContributionError::Limit);
        assert_eq!(
            ContributionLimits::new(0, 1024, TOKEN_FRAME_OVERHEAD).unwrap_err(),
            ContributionError::Invalid
        );
    }

    fn contribution_limits(
        max_bytes: usize,
        content: &str,
    ) -> Result<Admission, ContributionError> {
        let mut store =
            store(ContributionLimits::new(1, max_bytes, TOKEN_FRAME_OVERHEAD).expect("limits"));
        store.admit(
            authority("extension", 1, "extension", Trust::Untrusted),
            draft(ContributionKind::Document, "doc", 1, content, 1, 1_000),
            0,
        )
    }

    #[test]
    fn revisions_deduplicate_and_reject_stale_or_retyped_updates() {
        let mut store = store(ContributionLimits::default());
        let trusted = authority("operator", 1, "profile", Trust::Trusted);
        let first = draft(
            ContributionKind::Document,
            "guide",
            1,
            "first text",
            10,
            1_000,
        );
        let accepted = store
            .admit(trusted.clone(), first.clone(), 0)
            .expect("accepted");
        let initial_cost = match accepted {
            Admission::Accepted { cost, .. } => cost,
            other => panic!("unexpected admission {other:?}"),
        };
        assert_eq!(
            store.admit(trusted.clone(), first.clone(), 0).unwrap(),
            Admission::Duplicate
        );
        assert_eq!(store.len(), 1);
        assert_eq!(store.stored().bytes, initial_cost.bytes);

        let mut changed = first.clone();
        changed.content = "changed at same revision".into();
        assert_eq!(
            store.admit(trusted.clone(), changed, 0).unwrap_err(),
            ContributionError::Conflict
        );

        let mut second = first.clone();
        second.revision = 2;
        second.content = "updated text".into();
        let replaced = store
            .admit(trusted.clone(), second.clone(), 0)
            .expect("replacement");
        assert!(matches!(
            replaced,
            Admission::Replaced { from: 1, to: 2, .. }
        ));
        assert_eq!(store.len(), 1);
        assert_eq!(
            store
                .get(trusted.attribution(), "guide")
                .unwrap()
                .revision(),
            2
        );
        assert_eq!(
            store.stored().bytes,
            store
                .get(trusted.attribution(), "guide")
                .unwrap()
                .cost()
                .bytes
        );

        assert_eq!(
            store.admit(trusted.clone(), first, 0).unwrap_err(),
            ContributionError::Stale { current: 2 }
        );

        let mut retyped = second.clone();
        retyped.revision = 3;
        retyped.kind = ContributionKind::Memory;
        assert_eq!(
            store.admit(trusted.clone(), retyped, 0).unwrap_err(),
            ContributionError::Conflict
        );

        let untrusted = authority("operator", 1, "profile", Trust::Untrusted);
        let mut downgraded = second;
        downgraded.revision = 3;
        assert_eq!(
            store.admit(untrusted, downgraded, 0).unwrap_err(),
            ContributionError::Conflict
        );
    }

    #[test]
    fn selection_is_priority_ordered_budgeted_and_expiring() {
        let mut store = store(ContributionLimits::default());
        let trusted = authority("operator", 1, "profile", Trust::Trusted);
        let untrusted = authority("extension", 1, "extension", Trust::Untrusted);
        store
            .admit(
                trusted,
                draft(
                    ContributionKind::Instructions,
                    "rules",
                    1,
                    "always cite sources",
                    1,
                    1_000,
                ),
                0,
            )
            .unwrap();
        store
            .admit(
                untrusted.clone(),
                draft(
                    ContributionKind::Document,
                    "high",
                    1,
                    "longer high priority document",
                    200,
                    2_000,
                ),
                0,
            )
            .unwrap();
        store
            .admit(
                untrusted,
                draft(ContributionKind::Document, "low", 1, "short", 100, 2_000),
                0,
            )
            .unwrap();

        let all = store.select(
            10,
            Budget {
                max_bytes: 10_000,
                max_tokens: 10_000,
            },
        );
        assert_eq!(key_strings(&all), ["rules", "high", "low"]);
        assert_eq!(all.expired, 0);
        assert_eq!(all.skipped, 0);

        let low = all
            .contributions
            .iter()
            .find(|entry| entry.key() == "low")
            .expect("low contribution");
        let remaining = store.select(
            10,
            Budget {
                max_bytes: all.contributions[0].cost().bytes + low.cost().bytes,
                max_tokens: all.contributions[0].cost().tokens + low.cost().tokens,
            },
        );
        assert_eq!(key_strings(&remaining), ["rules", "low"]);
        assert_eq!(remaining.skipped, 1);

        let expired = store.select(
            1_000,
            Budget {
                max_bytes: 10_000,
                max_tokens: 10_000,
            },
        );
        assert_eq!(key_strings(&expired), ["high", "low"]);
        assert_eq!(expired.expired, 1);
        assert_eq!(store.prune(1_000), 1);
        assert_eq!(store.len(), 2);

        let mut scoped = self::store(ContributionLimits::default());
        let generation_one = authority("operator", 1, "profile", Trust::Trusted);
        let generation_two = authority("operator", 2, "profile", Trust::Trusted);
        for (generation, key) in [(1, "old"), (2, "new")] {
            scoped
                .admit(
                    authority("operator", generation, "profile", Trust::Trusted),
                    draft(
                        ContributionKind::Document,
                        key,
                        1,
                        "generation text",
                        1,
                        2_000,
                    ),
                    0,
                )
                .unwrap();
        }
        assert_eq!(scoped.revoke_scope(&operation_scope("operator", 1)), 1);
        assert_eq!(scoped.len(), 1);
        assert!(scoped.get(generation_one.attribution(), "old").is_none());
        assert!(scoped.get(generation_two.attribution(), "new").is_some());
    }

    fn provider(name: &str) -> ProviderBinding {
        ProviderBinding::new("decision-provider", "install", name, 1).expect("provider")
    }

    fn projection() -> ContextProjection {
        ContextProjection::new(
            "answer the pending tool request",
            vec!["evidence one".into()],
        )
        .expect("projection")
    }

    #[test]
    fn context_reference_is_bound_and_expires_or_revokes() {
        let mut contexts = DecisionContexts::new();
        let allowed = provider("connection-allowed");
        let wrong = provider("connection-wrong");
        let first = DecisionBinding::new("decision-1", allowed.clone(), 2_000).unwrap();
        let reference = contexts
            .issue(first, projection(), 100)
            .expect("context issued");
        assert_eq!(contexts.len(), 1);

        let duplicate = DecisionBinding::new("decision-1", allowed.clone(), 2_000).unwrap();
        assert_eq!(
            contexts.issue(duplicate, projection(), 100).unwrap_err(),
            ContributionError::Conflict
        );

        let checked = Cell::new(false);
        assert_eq!(
            contexts
                .read(&reference, "decision-1", &wrong, 100, || {
                    checked.set(true);
                    true
                })
                .unwrap_err(),
            ContextReadError::Denied
        );
        assert!(!checked.get());
        assert_eq!(
            contexts
                .read(&reference, "decision-other", &allowed, 100, || true)
                .unwrap_err(),
            ContextReadError::Denied
        );
        let value = contexts
            .read(&reference, "decision-1", &allowed, 100, || true)
            .expect("authorized read");
        assert_eq!(value.intent(), "answer the pending tool request");
        assert_eq!(value.evidence().len(), 1);
        assert_eq!(value.evidence()[0].as_str(), "evidence one");
        assert!(value.cost().bytes > value.intent().len());
        assert_eq!(contexts.len(), 1);

        let denied = DecisionBinding::new("decision-2", allowed.clone(), 2_000).unwrap();
        let denied_ref = contexts.issue(denied, projection(), 100).unwrap();
        assert_eq!(
            contexts
                .read(&denied_ref, "decision-2", &allowed, 100, || false)
                .unwrap_err(),
            ContextReadError::Revoked
        );
        assert_eq!(
            contexts
                .read(&denied_ref, "decision-2", &allowed, 100, || true)
                .unwrap_err(),
            ContextReadError::Unavailable
        );

        let expired = DecisionBinding::new("decision-3", allowed.clone(), 2_000).unwrap();
        let expired_ref = contexts.issue(expired, projection(), 100).unwrap();
        assert_eq!(
            contexts
                .read(&expired_ref, "decision-3", &allowed, 2_000, || true)
                .unwrap_err(),
            ContextReadError::Expired
        );
        assert_eq!(contexts.len(), 1);

        assert_eq!(contexts.settle("decision-1"), 1);
        assert_eq!(
            contexts
                .read(&reference, "decision-1", &allowed, 100, || true)
                .unwrap_err(),
            ContextReadError::Unavailable
        );

        let revoked = DecisionBinding::new("decision-4", allowed.clone(), 2_000).unwrap();
        let revoked_ref = contexts.issue(revoked, projection(), 100).unwrap();
        assert!(contexts.revoke(&revoked_ref));
        assert!(!contexts.revoke(&revoked_ref));
        assert_eq!(
            contexts
                .read(&revoked_ref, "decision-4", &allowed, 100, || true)
                .unwrap_err(),
            ContextReadError::Unavailable
        );

        let sweeping = DecisionBinding::new("decision-5", allowed, 2_000).unwrap();
        contexts.issue(sweeping, projection(), 100).unwrap();
        assert_eq!(contexts.expire(2_000), 1);
        assert!(contexts.is_empty());
    }

    #[test]
    fn preview_is_detached_and_approved_selection_budgets_only_approved_entries() {
        let mut store = store(ContributionLimits::default());
        let authority = authority("extension", 1, "extension", Trust::Untrusted);
        let high = draft(
            ContributionKind::Document,
            "high",
            1,
            "a much longer high-priority body",
            200,
            1_000,
        );
        let preview = store.preview_admission(&authority, &high, 0).unwrap();
        assert!(store.is_empty(), "preview must not admit");
        assert_eq!(preview.key(), "high");
        store.admit(authority.clone(), high, 0).unwrap();
        let admitted_high = store.get(authority.attribution(), "high").unwrap().clone();
        assert_eq!(preview, admitted_high);

        let low = draft(ContributionKind::Document, "low", 1, "short", 1, 1_000);
        store.admit(authority.clone(), low.clone(), 0).unwrap();
        let admitted_low = store.get(authority.attribution(), "low").unwrap().clone();
        let budget = Budget {
            max_bytes: admitted_high.cost().bytes,
            max_tokens: admitted_high.cost().tokens,
        };
        let selected = store.select_approved(0, budget, std::slice::from_ref(&admitted_low));
        assert_eq!(key_strings(&selected), ["low"]);
        assert_eq!(selected.used.bytes, admitted_low.cost().bytes);

        let mut replacement = low;
        replacement.revision = 2;
        replacement.content = "updated".into();
        store.admit(authority, replacement, 0).unwrap();
        let stale = store.select_approved(
            0,
            Budget {
                max_bytes: 10_000,
                max_tokens: 10_000,
            },
            &[admitted_low],
        );
        assert!(
            stale.contributions.is_empty(),
            "an approved snapshot cannot authorize a replaced revision"
        );
    }
}
