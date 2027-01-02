//! Transport-neutral lifecycle hook points and fail-closed outcome validation.
//!
//! Hooks are typed proposals at pre-dispatch gates, result review points and
//! cleanup points. They never carry approval authority: an outcome can deny,
//! escalate to the host's approval path, contribute bounded data or suggest,
//! but it can never approve a pending call or widen host policy. The host
//! combines the hook gate monotonically with its own gate through
//! [`HookResolution::combine`].
//!
//! Transport, deadlines, authentication and callback execution stay outside
//! this module. Callers collect bounded [`HookReply`] values with a deadline
//! and pass them to [`resolve_hooks`]. Failed optional hooks are ignored,
//! failed required gate hooks deny, and cleanup points always proceed.

pub const MAX_HOOK_ID_BYTES: usize = 64;
pub const MAX_HOOKS_PER_POINT: usize = 8;
pub const MAX_REASON_BYTES: usize = 512;
pub const MAX_SUGGESTION_BYTES: usize = 1024;
pub const MAX_CONTRIBUTION_BYTES: usize = 4096;
pub const MAX_HOOK_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 3_000;
/// Maximum turns one continuation outcome may request.
pub const MAX_CONTINUATION_STEP: u8 = 2;
/// Maximum total continuation turns a host budget may grant.
pub const MAX_CONTINUATION_BUDGET: u8 = 4;

const SECRET_MARKERS: &[&str] = &[
    "-----begin",
    "bearer ",
    "sk-",
    "akia",
    "ghp_",
    "xoxb-",
    "password=",
    "passwd=",
    "secret=",
    "api_key=",
    "apikey=",
    "client_secret",
];

fn contains_secret_marker(text: &str) -> bool {
    let lowered = text.to_lowercase();
    SECRET_MARKERS.iter().any(|marker| lowered.contains(marker))
}

fn is_bounded_display_text(text: &str, max_bytes: usize) -> bool {
    !text.is_empty()
        && text.len() <= max_bytes
        && !text.chars().any(char::is_control)
        && !contains_secret_marker(text)
}

fn is_bounded_content(text: &str, max_bytes: usize) -> bool {
    !text.is_empty()
        && text.len() <= max_bytes
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        && !contains_secret_marker(text)
}

fn valid_hook_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_HOOK_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookError {
    InvalidId,
    InvalidTimeout,
    InvalidReason,
    InvalidContribution,
    InvalidSuggestion,
    InvalidContinuation,
    ContinuationBudgetExhausted,
    OutcomeNotAllowed,
    PointMismatch,
    TooManyHooks,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookPhase {
    PreDispatch,
    ResultReview,
    Cleanup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookOutcomeKind {
    Continue,
    Deny,
    RequireApproval,
    Contribute,
    Suggest,
    ContinueBounded,
}

impl HookOutcomeKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Deny => "deny",
            Self::RequireApproval => "require_approval",
            Self::Contribute => "contribute",
            Self::Suggest => "suggest",
            Self::ContinueBounded => "continue_bounded",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HookPoint {
    BeforeSessionCreate,
    BeforeSessionRestore,
    SessionClose,
    BeforeRun,
    BeforeRunCompletion,
    RunCleanup,
    BeforeTurn,
    AfterTurnResult,
    BeforeModelRequest,
    AfterModelResponse,
    BeforeToolExecution,
    AfterToolExecution,
    ToolCleanup,
    BeforeFileMutation,
    BeforeContextAssembly,
    BeforeContextCompaction,
    BeforeTask,
    AfterTaskResult,
    BeforeApprovalRequest,
    AfterApprovalDecision,
}

impl HookPoint {
    pub const ALL: &'static [Self] = &[
        Self::BeforeSessionCreate,
        Self::BeforeSessionRestore,
        Self::SessionClose,
        Self::BeforeRun,
        Self::BeforeRunCompletion,
        Self::RunCleanup,
        Self::BeforeTurn,
        Self::AfterTurnResult,
        Self::BeforeModelRequest,
        Self::AfterModelResponse,
        Self::BeforeToolExecution,
        Self::AfterToolExecution,
        Self::ToolCleanup,
        Self::BeforeFileMutation,
        Self::BeforeContextAssembly,
        Self::BeforeContextCompaction,
        Self::BeforeTask,
        Self::AfterTaskResult,
        Self::BeforeApprovalRequest,
        Self::AfterApprovalDecision,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BeforeSessionCreate => "before_session_create",
            Self::BeforeSessionRestore => "before_session_restore",
            Self::SessionClose => "session_close",
            Self::BeforeRun => "before_run",
            Self::BeforeRunCompletion => "before_run_completion",
            Self::RunCleanup => "run_cleanup",
            Self::BeforeTurn => "before_turn",
            Self::AfterTurnResult => "after_turn_result",
            Self::BeforeModelRequest => "before_model_request",
            Self::AfterModelResponse => "after_model_response",
            Self::BeforeToolExecution => "before_tool_execution",
            Self::AfterToolExecution => "after_tool_execution",
            Self::ToolCleanup => "tool_cleanup",
            Self::BeforeFileMutation => "before_file_mutation",
            Self::BeforeContextAssembly => "before_context_assembly",
            Self::BeforeContextCompaction => "before_context_compaction",
            Self::BeforeTask => "before_task",
            Self::AfterTaskResult => "after_task_result",
            Self::BeforeApprovalRequest => "before_approval_request",
            Self::AfterApprovalDecision => "after_approval_decision",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "before_session_create" => Some(Self::BeforeSessionCreate),
            "before_session_restore" => Some(Self::BeforeSessionRestore),
            "session_close" => Some(Self::SessionClose),
            "before_run" => Some(Self::BeforeRun),
            "before_run_completion" => Some(Self::BeforeRunCompletion),
            "run_cleanup" => Some(Self::RunCleanup),
            "before_turn" => Some(Self::BeforeTurn),
            "after_turn_result" => Some(Self::AfterTurnResult),
            "before_model_request" => Some(Self::BeforeModelRequest),
            "after_model_response" => Some(Self::AfterModelResponse),
            "before_tool_execution" => Some(Self::BeforeToolExecution),
            "after_tool_execution" => Some(Self::AfterToolExecution),
            "tool_cleanup" => Some(Self::ToolCleanup),
            "before_file_mutation" => Some(Self::BeforeFileMutation),
            "before_context_assembly" => Some(Self::BeforeContextAssembly),
            "before_context_compaction" => Some(Self::BeforeContextCompaction),
            "before_task" => Some(Self::BeforeTask),
            "after_task_result" => Some(Self::AfterTaskResult),
            "before_approval_request" => Some(Self::BeforeApprovalRequest),
            "after_approval_decision" => Some(Self::AfterApprovalDecision),
            _ => None,
        }
    }

    #[must_use]
    pub fn phase(self) -> HookPhase {
        match self {
            Self::BeforeSessionCreate
            | Self::BeforeSessionRestore
            | Self::BeforeRun
            | Self::BeforeRunCompletion
            | Self::BeforeTurn
            | Self::BeforeModelRequest
            | Self::BeforeToolExecution
            | Self::BeforeFileMutation
            | Self::BeforeContextAssembly
            | Self::BeforeContextCompaction
            | Self::BeforeTask
            | Self::BeforeApprovalRequest => HookPhase::PreDispatch,
            Self::AfterTurnResult
            | Self::AfterModelResponse
            | Self::AfterToolExecution
            | Self::AfterTaskResult
            | Self::AfterApprovalDecision => HookPhase::ResultReview,
            Self::SessionClose | Self::RunCleanup | Self::ToolCleanup => HookPhase::Cleanup,
        }
    }

    #[must_use]
    pub fn is_cleanup(self) -> bool {
        self.phase() == HookPhase::Cleanup
    }

    #[must_use]
    pub fn allows(self, kind: HookOutcomeKind) -> bool {
        match self.phase() {
            HookPhase::Cleanup => {
                matches!(kind, HookOutcomeKind::Continue | HookOutcomeKind::Suggest)
            }
            HookPhase::PreDispatch => match kind {
                HookOutcomeKind::Continue
                | HookOutcomeKind::Deny
                | HookOutcomeKind::RequireApproval
                | HookOutcomeKind::Suggest => true,
                HookOutcomeKind::Contribute => matches!(
                    self,
                    Self::BeforeContextAssembly | Self::BeforeContextCompaction
                ),
                HookOutcomeKind::ContinueBounded => self == Self::BeforeRunCompletion,
            },
            HookPhase::ResultReview => match kind {
                HookOutcomeKind::Continue | HookOutcomeKind::Deny | HookOutcomeKind::Suggest => {
                    true
                }
                HookOutcomeKind::ContinueBounded => self == Self::AfterTurnResult,
                HookOutcomeKind::RequireApproval | HookOutcomeKind::Contribute => false,
            },
        }
    }
}

/// Bounded, caller-redacted reason text. The marker net rejects obvious secret
/// shapes; callers must still pre-redact before constructing a reason.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookReason(String);

impl HookReason {
    pub fn new(text: impl AsRef<str>) -> Result<Self, HookError> {
        let text = text.as_ref();
        if !is_bounded_display_text(text, MAX_REASON_BYTES) {
            return Err(HookError::InvalidReason);
        }
        Ok(Self(text.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn validate(&self) -> Result<(), HookError> {
        if !is_bounded_display_text(self.as_str(), MAX_REASON_BYTES) {
            return Err(HookError::InvalidReason);
        }
        Ok(())
    }
}

fn static_reason(text: &'static str) -> HookReason {
    HookReason(text.to_owned())
}

/// A typed hook proposal. There is deliberately no approval/allow variant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HookOutcome {
    Continue,
    Deny { reason: HookReason },
    RequireApproval { reason: HookReason },
    Contribute { text: String },
    Suggest { text: String },
    ContinueBounded { turns: u8, reason: HookReason },
}

impl HookOutcome {
    #[must_use]
    pub fn kind(&self) -> HookOutcomeKind {
        match self {
            Self::Continue => HookOutcomeKind::Continue,
            Self::Deny { .. } => HookOutcomeKind::Deny,
            Self::RequireApproval { .. } => HookOutcomeKind::RequireApproval,
            Self::Contribute { .. } => HookOutcomeKind::Contribute,
            Self::Suggest { .. } => HookOutcomeKind::Suggest,
            Self::ContinueBounded { .. } => HookOutcomeKind::ContinueBounded,
        }
    }

    /// Bounds and phase rules. Rejecting an outcome is fail-closed for a
    /// required gate hook and ignored for an optional hook.
    pub fn validate(&self, point: HookPoint) -> Result<(), HookError> {
        if !point.allows(self.kind()) {
            return Err(HookError::OutcomeNotAllowed);
        }
        match self {
            Self::Continue => Ok(()),
            Self::Deny { reason } | Self::RequireApproval { reason } => reason.validate(),
            Self::Contribute { text } => {
                if is_bounded_content(text, MAX_CONTRIBUTION_BYTES) {
                    Ok(())
                } else {
                    Err(HookError::InvalidContribution)
                }
            }
            Self::Suggest { text } => {
                if is_bounded_content(text, MAX_SUGGESTION_BYTES) {
                    Ok(())
                } else {
                    Err(HookError::InvalidSuggestion)
                }
            }
            Self::ContinueBounded { turns, reason } => {
                reason.validate()?;
                if *turns == 0 || *turns > MAX_CONTINUATION_STEP {
                    return Err(HookError::InvalidContinuation);
                }
                Ok(())
            }
        }
    }
}

/// Host-validated hook registration. `required` only affects gate failures;
/// cleanup points still proceed when a required cleanup hook fails.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookRegistration {
    id: String,
    point: HookPoint,
    required: bool,
    timeout_ms: u64,
}

impl HookRegistration {
    pub fn new(
        id: impl Into<String>,
        point: HookPoint,
        required: bool,
        timeout_ms: u64,
    ) -> Result<Self, HookError> {
        let id = id.into();
        if !valid_hook_id(&id) {
            return Err(HookError::InvalidId);
        }
        if timeout_ms == 0 || timeout_ms > MAX_HOOK_TIMEOUT_MS {
            return Err(HookError::InvalidTimeout);
        }
        Ok(Self {
            id,
            point,
            required,
            timeout_ms,
        })
    }

    pub fn with_default_timeout(
        id: impl Into<String>,
        point: HookPoint,
        required: bool,
    ) -> Result<Self, HookError> {
        Self::new(id, point, required, DEFAULT_HOOK_TIMEOUT_MS)
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn point(&self) -> HookPoint {
        self.point
    }

    #[must_use]
    pub fn required(&self) -> bool {
        self.required
    }

    #[must_use]
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    #[must_use]
    pub fn reply(&self, outcome: Result<HookOutcome, HookFailure>) -> HookReply {
        HookReply {
            hook: self.clone(),
            outcome,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookFailure {
    Timeout,
    Unavailable,
    Revoked,
    Disconnected,
    Cancelled,
    Invalid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookReply {
    hook: HookRegistration,
    outcome: Result<HookOutcome, HookFailure>,
}

impl HookReply {
    #[must_use]
    pub fn new(hook: HookRegistration, outcome: Result<HookOutcome, HookFailure>) -> Self {
        Self { hook, outcome }
    }

    #[must_use]
    pub fn hook(&self) -> &HookRegistration {
        &self.hook
    }

    #[must_use]
    pub fn outcome(&self) -> &Result<HookOutcome, HookFailure> {
        &self.outcome
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookContribution {
    hook_id: String,
    text: String,
}

impl HookContribution {
    #[must_use]
    pub fn hook_id(&self) -> &str {
        &self.hook_id
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookSuggestion {
    hook_id: String,
    text: String,
}

impl HookSuggestion {
    #[must_use]
    pub fn hook_id(&self) -> &str {
        &self.hook_id
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookDiagnostic {
    HookFailed { required: bool },
    HookInvalid { required: bool },
    ContinuationBudgetExceeded,
    TooManyHooks,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookDenyCause {
    Proposed,
    RequiredHookFailed(HookFailure),
    RequiredHookInvalid(HookError),
    TooManyHooks,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HookGate {
    /// No hook restriction; host admission, policy and approval still apply.
    Proceed,
    RequireApproval {
        reason: HookReason,
    },
    Deny {
        cause: HookDenyCause,
        reason: HookReason,
    },
    /// Cleanup points always proceed even when hooks fail or are invalid.
    Cleanup,
}

/// The host's own gate before hook proposals are applied. `Proceed` means the
/// host gate itself requires no approval; it is not an approval decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostGate {
    Proceed,
    RequireApproval,
    Deny,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookResolution {
    pub gate: HookGate,
    pub contributions: Vec<HookContribution>,
    pub suggestions: Vec<HookSuggestion>,
    pub continuation_turns: u8,
    pub continuation_reason: Option<HookReason>,
    pub diagnostics: Vec<HookDiagnostic>,
}

impl HookResolution {
    /// Combines hook restrictions with the host gate monotonically. Hooks can
    /// only keep or add restrictions; they never convert approval or denial
    /// into `Proceed`.
    #[must_use]
    pub fn combine(&self, host: HostGate) -> HostGate {
        match self.gate {
            HookGate::Deny { .. } => HostGate::Deny,
            HookGate::RequireApproval { .. } => {
                if host == HostGate::Deny {
                    HostGate::Deny
                } else {
                    HostGate::RequireApproval
                }
            }
            HookGate::Proceed | HookGate::Cleanup => host,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContinuationBudget {
    limit: u8,
    remaining: u8,
}

impl ContinuationBudget {
    pub fn new(limit: u8) -> Result<Self, HookError> {
        if limit > MAX_CONTINUATION_BUDGET {
            return Err(HookError::InvalidContinuation);
        }
        Ok(Self {
            limit,
            remaining: limit,
        })
    }

    #[must_use]
    pub fn limit(&self) -> u8 {
        self.limit
    }

    #[must_use]
    pub fn remaining(&self) -> u8 {
        self.remaining
    }

    #[must_use]
    pub fn is_exhausted(&self) -> bool {
        self.remaining == 0
    }

    pub fn try_consume(&mut self, turns: u8) -> Result<(), HookError> {
        if turns == 0 {
            return Err(HookError::InvalidContinuation);
        }
        if turns > self.remaining {
            return Err(HookError::ContinuationBudgetExhausted);
        }
        self.remaining -= turns;
        Ok(())
    }
}

impl Default for ContinuationBudget {
    fn default() -> Self {
        Self {
            limit: MAX_CONTINUATION_BUDGET,
            remaining: MAX_CONTINUATION_BUDGET,
        }
    }
}

/// Validates and combines bounded hook replies for one lifecycle point.
///
/// Ordering is deterministic (caller order). Deny wins over require-approval
/// and continue. Optional failures or invalid outcomes are discarded with a
/// diagnostic; required gate failures deny. Cleanup points always resolve to
/// [`HookGate::Cleanup`] without consuming continuation budget. An aggregate
/// continuation request that exceeds the remaining budget is rejected whole
/// and leaves the budget unchanged.
#[must_use]
pub fn resolve_hooks(
    point: HookPoint,
    replies: &[HookReply],
    continuation: &mut ContinuationBudget,
) -> HookResolution {
    let cleanup = point.is_cleanup();
    if replies.len() > MAX_HOOKS_PER_POINT {
        let diagnostics = vec![HookDiagnostic::TooManyHooks];
        return if cleanup {
            HookResolution {
                gate: HookGate::Cleanup,
                contributions: Vec::new(),
                suggestions: Vec::new(),
                continuation_turns: 0,
                continuation_reason: None,
                diagnostics,
            }
        } else {
            HookResolution {
                gate: HookGate::Deny {
                    cause: HookDenyCause::TooManyHooks,
                    reason: static_reason("hook limit exceeded"),
                },
                contributions: Vec::new(),
                suggestions: Vec::new(),
                continuation_turns: 0,
                continuation_reason: None,
                diagnostics,
            }
        };
    }

    let mut gate = HookGate::Proceed;
    let mut contributions = Vec::new();
    let mut suggestions = Vec::new();
    let mut diagnostics = Vec::new();
    let mut requested_turns = 0u8;
    let mut continuation_reason = None;

    for reply in replies {
        let hook = &reply.hook;
        if hook.point() != point {
            record_invalid(
                HookError::PointMismatch,
                hook.required(),
                cleanup,
                &mut gate,
                &mut diagnostics,
            );
            continue;
        }
        match &reply.outcome {
            Err(failure) => {
                if cleanup {
                    diagnostics.push(HookDiagnostic::HookFailed {
                        required: hook.required(),
                    });
                } else if hook.required() {
                    diagnostics.push(HookDiagnostic::HookFailed { required: true });
                    if !matches!(gate, HookGate::Deny { .. }) {
                        gate = HookGate::Deny {
                            cause: HookDenyCause::RequiredHookFailed(*failure),
                            reason: static_reason("required hook failed"),
                        };
                    }
                } else {
                    diagnostics.push(HookDiagnostic::HookFailed { required: false });
                }
            }
            Ok(outcome) => match outcome.validate(point) {
                Err(error) => {
                    record_invalid(error, hook.required(), cleanup, &mut gate, &mut diagnostics)
                }
                Ok(()) => match outcome {
                    HookOutcome::Continue => {}
                    HookOutcome::Deny { reason } => {
                        if !matches!(gate, HookGate::Deny { .. }) {
                            gate = HookGate::Deny {
                                cause: HookDenyCause::Proposed,
                                reason: reason.clone(),
                            };
                        }
                    }
                    HookOutcome::RequireApproval { reason } => {
                        if matches!(gate, HookGate::Proceed) {
                            gate = HookGate::RequireApproval {
                                reason: reason.clone(),
                            };
                        }
                    }
                    HookOutcome::Contribute { text } => {
                        contributions.push(HookContribution {
                            hook_id: hook.id().to_owned(),
                            text: text.clone(),
                        });
                    }
                    HookOutcome::Suggest { text } => {
                        suggestions.push(HookSuggestion {
                            hook_id: hook.id().to_owned(),
                            text: text.clone(),
                        });
                    }
                    HookOutcome::ContinueBounded { turns, reason } => {
                        if requested_turns == 0 {
                            continuation_reason = Some(reason.clone());
                        }
                        requested_turns = requested_turns.saturating_add(*turns);
                    }
                },
            },
        }
    }

    if cleanup {
        return HookResolution {
            gate: HookGate::Cleanup,
            contributions: Vec::new(),
            suggestions,
            continuation_turns: 0,
            continuation_reason: None,
            diagnostics,
        };
    }
    if !matches!(gate, HookGate::Proceed) {
        return HookResolution {
            gate,
            contributions: Vec::new(),
            suggestions: Vec::new(),
            continuation_turns: 0,
            continuation_reason: None,
            diagnostics,
        };
    }

    let mut accepted_turns = 0;
    let mut accepted_reason = None;
    if requested_turns > 0 {
        if continuation.try_consume(requested_turns).is_ok() {
            accepted_turns = requested_turns;
            accepted_reason = continuation_reason;
        } else {
            diagnostics.push(HookDiagnostic::ContinuationBudgetExceeded);
        }
    }
    HookResolution {
        gate,
        contributions,
        suggestions,
        continuation_turns: accepted_turns,
        continuation_reason: accepted_reason,
        diagnostics,
    }
}

fn record_invalid(
    error: HookError,
    required: bool,
    cleanup: bool,
    gate: &mut HookGate,
    diagnostics: &mut Vec<HookDiagnostic>,
) {
    if cleanup {
        diagnostics.push(HookDiagnostic::HookInvalid { required });
    } else if required {
        diagnostics.push(HookDiagnostic::HookInvalid { required: true });
        if !matches!(gate, HookGate::Deny { .. }) {
            *gate = HookGate::Deny {
                cause: HookDenyCause::RequiredHookInvalid(error),
                reason: static_reason("required hook outcome is invalid"),
            };
        }
    } else {
        diagnostics.push(HookDiagnostic::HookInvalid { required: false });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn reg(id: &str, point: HookPoint, required: bool) -> HookRegistration {
        HookRegistration::with_default_timeout(id, point, required).expect("valid registration")
    }

    fn reason(text: &str) -> HookReason {
        HookReason::new(text).expect("valid reason")
    }

    #[test]
    fn points_are_closed_and_phase_rules_match_design() {
        assert_eq!(HookPoint::ALL.len(), 20);
        let mut names = BTreeSet::new();
        for &point in HookPoint::ALL {
            assert_eq!(HookPoint::parse(point.as_str()), Some(point));
            assert!(names.insert(point.as_str()), "unique name");
            assert_eq!(point.is_cleanup(), point.phase() == HookPhase::Cleanup);
        }
        assert_eq!(HookPoint::parse("unknown"), None);
        assert_eq!(HookPoint::BeforeRun.phase(), HookPhase::PreDispatch);
        assert_eq!(
            HookPoint::AfterToolExecution.phase(),
            HookPhase::ResultReview
        );
        assert_eq!(HookPoint::RunCleanup.phase(), HookPhase::Cleanup);

        assert!(HookPoint::BeforeRunCompletion.allows(HookOutcomeKind::ContinueBounded));
        assert!(!HookPoint::BeforeToolExecution.allows(HookOutcomeKind::ContinueBounded));
        assert!(HookPoint::BeforeContextCompaction.allows(HookOutcomeKind::Contribute));
        assert!(!HookPoint::BeforeToolExecution.allows(HookOutcomeKind::Contribute));
        assert!(HookPoint::AfterToolExecution.allows(HookOutcomeKind::Suggest));
        assert!(!HookPoint::AfterToolExecution.allows(HookOutcomeKind::RequireApproval));
        assert!(!HookPoint::RunCleanup.allows(HookOutcomeKind::Deny));
    }

    #[test]
    fn pre_dispatch_and_result_review_validate_independently() {
        let mut budget = ContinuationBudget::default();
        let require = HookOutcome::RequireApproval {
            reason: reason("operator gate"),
        };
        assert_eq!(require.validate(HookPoint::BeforeToolExecution), Ok(()));
        assert_eq!(
            require.validate(HookPoint::AfterToolExecution),
            Err(HookError::OutcomeNotAllowed)
        );

        let pre = reg("policy", HookPoint::BeforeToolExecution, true);
        let denied = resolve_hooks(
            HookPoint::BeforeToolExecution,
            &[pre.reply(Ok(HookOutcome::Deny {
                reason: reason("blocked before effect"),
            }))],
            &mut budget,
        );
        assert!(matches!(
            denied.gate,
            HookGate::Deny {
                cause: HookDenyCause::Proposed,
                ..
            }
        ));

        let result = reg("review", HookPoint::AfterToolExecution, true);
        let reviewed = resolve_hooks(
            HookPoint::AfterToolExecution,
            &[result.reply(Ok(HookOutcome::Suggest {
                text: "checked result".into(),
            }))],
            &mut budget,
        );
        assert_eq!(reviewed.gate, HookGate::Proceed);
        assert_eq!(reviewed.suggestions.len(), 1);
        assert_eq!(reviewed.suggestions[0].hook_id(), "review");
        assert_eq!(reviewed.suggestions[0].text(), "checked result");

        let invalid = resolve_hooks(
            HookPoint::AfterToolExecution,
            &[result.reply(Ok(HookOutcome::RequireApproval {
                reason: reason("too late"),
            }))],
            &mut budget,
        );
        assert!(matches!(
            invalid.gate,
            HookGate::Deny {
                cause: HookDenyCause::RequiredHookInvalid(HookError::OutcomeNotAllowed),
                ..
            }
        ));

        let bounded = HookOutcome::ContinueBounded {
            turns: 1,
            reason: reason("iterate"),
        };
        assert_eq!(
            bounded.validate(HookPoint::BeforeToolExecution),
            Err(HookError::OutcomeNotAllowed)
        );
        assert_eq!(bounded.validate(HookPoint::BeforeRunCompletion), Ok(()));
    }

    #[test]
    fn required_gate_failure_denies_while_optional_failure_is_ignored() {
        let mut budget = ContinuationBudget::default();
        let required = reg("required", HookPoint::BeforeRun, true);
        let optional = reg("optional", HookPoint::BeforeRun, false);

        let ignored = resolve_hooks(
            HookPoint::BeforeRun,
            &[optional.reply(Err(HookFailure::Timeout))],
            &mut budget,
        );
        assert_eq!(ignored.gate, HookGate::Proceed);
        assert_eq!(
            ignored.diagnostics,
            vec![HookDiagnostic::HookFailed { required: false }]
        );

        let denied = resolve_hooks(
            HookPoint::BeforeRun,
            &[required.reply(Err(HookFailure::Timeout))],
            &mut budget,
        );
        assert!(matches!(
            denied.gate,
            HookGate::Deny {
                cause: HookDenyCause::RequiredHookFailed(HookFailure::Timeout),
                ..
            }
        ));

        let optional_deny = resolve_hooks(
            HookPoint::BeforeRun,
            &[optional.reply(Ok(HookOutcome::Deny {
                reason: reason("deny wins"),
            }))],
            &mut budget,
        );
        assert!(matches!(
            optional_deny.gate,
            HookGate::Deny {
                cause: HookDenyCause::Proposed,
                ..
            }
        ));

        let late = HookOutcome::RequireApproval {
            reason: reason("late"),
        };
        let optional_invalid = resolve_hooks(
            HookPoint::AfterModelResponse,
            &[reg("o", HookPoint::AfterModelResponse, false).reply(Ok(late.clone()))],
            &mut budget,
        );
        assert_eq!(optional_invalid.gate, HookGate::Proceed);
        assert_eq!(
            optional_invalid.diagnostics,
            vec![HookDiagnostic::HookInvalid { required: false }]
        );
        let required_invalid = resolve_hooks(
            HookPoint::AfterModelResponse,
            &[reg("r", HookPoint::AfterModelResponse, true).reply(Ok(late))],
            &mut budget,
        );
        assert!(matches!(
            required_invalid.gate,
            HookGate::Deny {
                cause: HookDenyCause::RequiredHookInvalid(HookError::OutcomeNotAllowed),
                ..
            }
        ));

        let continue_reply = required.reply(Ok(HookOutcome::Continue));
        assert_eq!(
            resolve_hooks(HookPoint::BeforeRun, &[continue_reply], &mut budget).gate,
            HookGate::Proceed
        );

        let many = reg("many", HookPoint::BeforeRun, false);
        let replies: Vec<_> = (0..=MAX_HOOKS_PER_POINT)
            .map(|_| many.reply(Ok(HookOutcome::Continue)))
            .collect();
        let too_many = resolve_hooks(HookPoint::BeforeRun, &replies, &mut budget);
        assert!(matches!(
            too_many.gate,
            HookGate::Deny {
                cause: HookDenyCause::TooManyHooks,
                ..
            }
        ));

        let wrong_point = reg("wrong", HookPoint::BeforeTurn, true);
        let mismatch = resolve_hooks(
            HookPoint::BeforeRun,
            &[wrong_point.reply(Ok(HookOutcome::Continue))],
            &mut budget,
        );
        assert!(matches!(
            mismatch.gate,
            HookGate::Deny {
                cause: HookDenyCause::RequiredHookInvalid(HookError::PointMismatch),
                ..
            }
        ));
    }

    #[test]
    fn cleanup_always_proceeds_even_with_required_failures_and_invalid_outcomes() {
        let mut budget = ContinuationBudget::new(1).expect("budget");
        let required = reg("cleanup", HookPoint::RunCleanup, true);
        let replies = vec![
            required.reply(Err(HookFailure::Timeout)),
            required.reply(Ok(HookOutcome::Deny {
                reason: reason("must not block"),
            })),
        ];
        let resolution = resolve_hooks(HookPoint::RunCleanup, &replies, &mut budget);
        assert_eq!(resolution.gate, HookGate::Cleanup);
        assert_eq!(resolution.continuation_turns, 0);
        assert_eq!(resolution.contributions.len(), 0);
        assert_eq!(
            resolution.diagnostics,
            vec![
                HookDiagnostic::HookFailed { required: true },
                HookDiagnostic::HookInvalid { required: true },
            ]
        );
        assert_eq!(budget.remaining(), 1);

        let suggestion = resolve_hooks(
            HookPoint::SessionClose,
            &[
                reg("note", HookPoint::SessionClose, false).reply(Ok(HookOutcome::Suggest {
                    text: "close".into(),
                })),
            ],
            &mut budget,
        );
        assert_eq!(suggestion.gate, HookGate::Cleanup);
        assert_eq!(suggestion.suggestions.len(), 1);

        let many = reg("cleanup-many", HookPoint::ToolCleanup, false);
        let replies: Vec<_> = (0..=MAX_HOOKS_PER_POINT)
            .map(|_| many.reply(Ok(HookOutcome::Continue)))
            .collect();
        let too_many = resolve_hooks(HookPoint::ToolCleanup, &replies, &mut budget);
        assert_eq!(too_many.gate, HookGate::Cleanup);
        assert_eq!(too_many.diagnostics, vec![HookDiagnostic::TooManyHooks]);
    }

    #[test]
    fn continuation_budget_is_bounded_and_rejects_excess_requests_whole() {
        assert_eq!(
            ContinuationBudget::new(MAX_CONTINUATION_BUDGET + 1),
            Err(HookError::InvalidContinuation)
        );
        let mut budget = ContinuationBudget::new(2).expect("budget");
        let hook = reg("continue", HookPoint::BeforeRunCompletion, false);
        let one = HookOutcome::ContinueBounded {
            turns: 1,
            reason: reason("iterate"),
        };
        let first = resolve_hooks(
            HookPoint::BeforeRunCompletion,
            &[hook.reply(Ok(one.clone()))],
            &mut budget,
        );
        assert_eq!(first.gate, HookGate::Proceed);
        assert_eq!(first.continuation_turns, 1);
        assert_eq!(
            first
                .continuation_reason
                .as_ref()
                .map(|value| value.as_str()),
            Some("iterate")
        );
        assert_eq!(budget.remaining(), 1);

        let too_many_turns = HookOutcome::ContinueBounded {
            turns: MAX_CONTINUATION_STEP + 1,
            reason: reason("oversized"),
        };
        assert_eq!(
            too_many_turns.validate(HookPoint::BeforeRunCompletion),
            Err(HookError::InvalidContinuation)
        );
        let zero_turns = HookOutcome::ContinueBounded {
            turns: 0,
            reason: reason("zero"),
        };
        assert_eq!(
            zero_turns.validate(HookPoint::BeforeRunCompletion),
            Err(HookError::InvalidContinuation)
        );

        let second = resolve_hooks(
            HookPoint::BeforeRunCompletion,
            &[
                hook.reply(Ok(one.clone())),
                reg("continue-two", HookPoint::BeforeRunCompletion, false).reply(Ok(one.clone())),
            ],
            &mut budget,
        );
        assert_eq!(second.gate, HookGate::Proceed);
        assert_eq!(second.continuation_turns, 0);
        assert!(second.continuation_reason.is_none());
        assert_eq!(
            second.diagnostics,
            vec![HookDiagnostic::ContinuationBudgetExceeded]
        );
        assert_eq!(budget.remaining(), 1);

        let accepted = resolve_hooks(
            HookPoint::AfterTurnResult,
            &[reg("turn", HookPoint::AfterTurnResult, false).reply(Ok(one.clone()))],
            &mut budget,
        );
        assert_eq!(accepted.continuation_turns, 1);
        assert_eq!(budget.remaining(), 0);
        assert!(budget.is_exhausted());

        let exhausted = resolve_hooks(
            HookPoint::BeforeRunCompletion,
            &[hook.reply(Ok(one))],
            &mut budget,
        );
        assert_eq!(exhausted.continuation_turns, 0);
        assert_eq!(
            exhausted.diagnostics,
            vec![HookDiagnostic::ContinuationBudgetExceeded]
        );
        assert_eq!(budget.remaining(), 0);

        let mut untouched = ContinuationBudget::new(1).expect("budget");
        let denied = resolve_hooks(
            HookPoint::BeforeRunCompletion,
            &[
                reg("stop", HookPoint::BeforeRunCompletion, false).reply(Ok(HookOutcome::Deny {
                    reason: reason("stop"),
                })),
                hook.reply(Ok(HookOutcome::ContinueBounded {
                    turns: 1,
                    reason: reason("extra"),
                })),
            ],
            &mut untouched,
        );
        assert!(matches!(denied.gate, HookGate::Deny { .. }));
        assert_eq!(denied.continuation_turns, 0);
        assert_eq!(untouched.remaining(), 1);
    }

    #[test]
    fn hooks_never_grant_approval_and_gate_combination_is_monotonic() {
        let mut budget = ContinuationBudget::default();
        let require = resolve_hooks(
            HookPoint::BeforeToolExecution,
            &[
                reg("require", HookPoint::BeforeToolExecution, false).reply(Ok(
                    HookOutcome::RequireApproval {
                        reason: reason("needs operator"),
                    },
                )),
            ],
            &mut budget,
        );
        assert!(matches!(require.gate, HookGate::RequireApproval { .. }));
        assert_eq!(
            require.combine(HostGate::Proceed),
            HostGate::RequireApproval
        );
        assert_eq!(
            require.combine(HostGate::RequireApproval),
            HostGate::RequireApproval
        );
        assert_eq!(require.combine(HostGate::Deny), HostGate::Deny);

        let proceed = resolve_hooks(
            HookPoint::BeforeToolExecution,
            &[reg("continue", HookPoint::BeforeToolExecution, true)
                .reply(Ok(HookOutcome::Continue))],
            &mut budget,
        );
        assert_eq!(proceed.gate, HookGate::Proceed);
        assert_eq!(
            proceed.combine(HostGate::RequireApproval),
            HostGate::RequireApproval
        );
        assert_eq!(proceed.combine(HostGate::Deny), HostGate::Deny);

        let denied = resolve_hooks(
            HookPoint::BeforeToolExecution,
            &[
                reg("deny", HookPoint::BeforeToolExecution, false).reply(Ok(HookOutcome::Deny {
                    reason: reason("no"),
                })),
            ],
            &mut budget,
        );
        assert_eq!(denied.combine(HostGate::Proceed), HostGate::Deny);

        assert_eq!(
            HookOutcome::RequireApproval {
                reason: reason("too late"),
            }
            .validate(HookPoint::AfterApprovalDecision),
            Err(HookError::OutcomeNotAllowed)
        );
        assert_eq!(
            HookOutcome::Continue.validate(HookPoint::AfterApprovalDecision),
            Ok(())
        );
    }

    #[test]
    fn contributions_are_bounded_attributed_and_dropped_when_gated() {
        let mut budget = ContinuationBudget::default();
        let contribution = resolve_hooks(
            HookPoint::BeforeContextAssembly,
            &[
                reg("memory", HookPoint::BeforeContextAssembly, false).reply(Ok(
                    HookOutcome::Contribute {
                        text: "fact one".into(),
                    },
                )),
            ],
            &mut budget,
        );
        assert_eq!(contribution.gate, HookGate::Proceed);
        assert_eq!(contribution.contributions.len(), 1);
        assert_eq!(contribution.contributions[0].hook_id(), "memory");
        assert_eq!(contribution.contributions[0].text(), "fact one");

        let gated = resolve_hooks(
            HookPoint::BeforeContextAssembly,
            &[
                reg("memory", HookPoint::BeforeContextAssembly, false).reply(Ok(
                    HookOutcome::Contribute {
                        text: "fact two".into(),
                    },
                )),
                reg("gate", HookPoint::BeforeContextAssembly, true).reply(Ok(
                    HookOutcome::RequireApproval {
                        reason: reason("approve context"),
                    },
                )),
            ],
            &mut budget,
        );
        assert!(matches!(gated.gate, HookGate::RequireApproval { .. }));
        assert!(gated.contributions.is_empty());
        assert!(gated.suggestions.is_empty());
    }

    #[test]
    fn identifiers_reasons_and_advisory_payloads_are_bounded_and_redacted() {
        assert_eq!(
            HookRegistration::new("", HookPoint::BeforeRun, false, DEFAULT_HOOK_TIMEOUT_MS),
            Err(HookError::InvalidId)
        );
        assert_eq!(
            HookRegistration::new(
                "bad id",
                HookPoint::BeforeRun,
                false,
                DEFAULT_HOOK_TIMEOUT_MS
            ),
            Err(HookError::InvalidId)
        );
        assert_eq!(
            HookRegistration::new(
                "x".repeat(MAX_HOOK_ID_BYTES + 1),
                HookPoint::BeforeRun,
                false,
                DEFAULT_HOOK_TIMEOUT_MS,
            ),
            Err(HookError::InvalidId)
        );
        assert_eq!(
            HookRegistration::new("ok-id_1", HookPoint::BeforeRun, false, 0),
            Err(HookError::InvalidTimeout)
        );
        assert_eq!(
            HookRegistration::new(
                "ok-id_1",
                HookPoint::BeforeRun,
                false,
                MAX_HOOK_TIMEOUT_MS + 1,
            ),
            Err(HookError::InvalidTimeout)
        );
        assert!(
            HookRegistration::new("ok-id_1", HookPoint::BeforeRun, false, MAX_HOOK_TIMEOUT_MS)
                .is_ok()
        );

        let oversized_reason = "x".repeat(MAX_REASON_BYTES + 1);
        for bad in [
            "",
            oversized_reason.as_str(),
            "line\nbreak",
            "api_key=secret",
            "BeArEr token",
        ] {
            assert_eq!(HookReason::new(bad), Err(HookError::InvalidReason));
        }
        assert_eq!(
            HookReason::new("operator denied unsafe write")
                .expect("reason")
                .as_str(),
            "operator denied unsafe write"
        );

        assert_eq!(
            HookOutcome::Contribute {
                text: String::new()
            }
            .validate(HookPoint::BeforeContextAssembly),
            Err(HookError::InvalidContribution)
        );
        let oversized_contribution = "x".repeat(MAX_CONTRIBUTION_BYTES + 1);
        assert_eq!(
            HookOutcome::Contribute {
                text: oversized_contribution,
            }
            .validate(HookPoint::BeforeContextAssembly),
            Err(HookError::InvalidContribution)
        );
        assert_eq!(
            HookOutcome::Contribute {
                text: "secret=abc".into(),
            }
            .validate(HookPoint::BeforeContextAssembly),
            Err(HookError::InvalidContribution)
        );
        assert_eq!(
            HookOutcome::Contribute {
                text: "line one\nline two".into(),
            }
            .validate(HookPoint::BeforeContextAssembly),
            Ok(())
        );

        let oversized_suggestion = "x".repeat(MAX_SUGGESTION_BYTES + 1);
        assert_eq!(
            HookOutcome::Suggest {
                text: oversized_suggestion,
            }
            .validate(HookPoint::AfterToolExecution),
            Err(HookError::InvalidSuggestion)
        );
        assert_eq!(
            HookOutcome::Suggest {
                text: "api_key=abc".into(),
            }
            .validate(HookPoint::AfterToolExecution),
            Err(HookError::InvalidSuggestion)
        );
        assert_eq!(
            HookOutcome::Suggest {
                text: "review passed".into(),
            }
            .validate(HookPoint::AfterToolExecution),
            Ok(())
        );
    }
}
