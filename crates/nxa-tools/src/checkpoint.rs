//! Trusted-primary checkpoint capture acknowledgement and separately
//! authorized compare-and-restore for regular workspace files.
//!
//! This module is a domain boundary only: the host injects a
//! [`CheckpointPort`] that owns private snapshot storage and performs an
//! atomic compare-and-restore. No model-facing tool is registered here.

use nxa_core::{
    EffectState, Evidence, ExecutionStatus, ToolCall, ToolContext, ToolOutcome, ToolPort,
    ToolRegistration, ToolSpec,
};
use std::collections::BTreeMap;

pub const MAX_CHECKPOINT_ID_BYTES: usize = 128;
pub const MAX_BINDING_ID_BYTES: usize = 128;
pub const MAX_REVISION_BYTES: usize = 128;
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_CAPTURES: usize = 64;
pub const MAX_GAPS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckpointError {
    Invalid,
    Limit,
    Unavailable,
    Forbidden,
    Conflict,
    InvalidAck,
    Uncertain,
}

/// Absence is an explicit pre/post state for new-file creation and deletion.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum FileRevision {
    Absent,
    Present(String),
}

impl FileRevision {
    fn valid(&self) -> bool {
        match self {
            Self::Absent => true,
            Self::Present(revision) => {
                !revision.is_empty()
                    && revision.len() <= MAX_REVISION_BYTES
                    && !revision.chars().any(char::is_control)
            }
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckpointId(String);

impl CheckpointId {
    pub fn new(value: impl Into<String>) -> Result<Self, CheckpointError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > MAX_CHECKPOINT_ID_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(CheckpointError::Invalid);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Exact identity of one tracked mutation. `revision` is the pre-edit state
/// bound into both capture and restore.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CaptureBinding {
    pub session: String,
    pub run: String,
    pub call: String,
    pub path: String,
    pub revision: FileRevision,
}

impl CaptureBinding {
    pub fn new(
        session: impl Into<String>,
        run: impl Into<String>,
        call: impl Into<String>,
        path: impl Into<String>,
        revision: FileRevision,
    ) -> Result<Self, CheckpointError> {
        let binding = Self {
            session: session.into(),
            run: run.into(),
            call: call.into(),
            path: path.into(),
            revision,
        };
        binding.validate()?;
        Ok(binding)
    }

    fn validate(&self) -> Result<(), CheckpointError> {
        if !valid_binding_id(&self.session)
            || !valid_binding_id(&self.run)
            || !valid_binding_id(&self.call)
            || self.path.is_empty()
            || self.path.len() > MAX_PATH_BYTES
            || self.path.contains('\0')
            || !self.revision.valid()
        {
            return Err(CheckpointError::Invalid);
        }
        Ok(())
    }

    fn same_slot(&self, other: &Self) -> bool {
        self.session == other.session
            && self.run == other.run
            && self.call == other.call
            && self.path == other.path
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptureRequest {
    pub binding: CaptureBinding,
    pub expected_after: FileRevision,
}

impl CaptureRequest {
    fn validate(&self) -> Result<(), CheckpointError> {
        self.binding.validate()?;
        if !self.expected_after.valid() {
            return Err(CheckpointError::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptureAck {
    pub binding: CaptureBinding,
    pub expected_after: FileRevision,
    pub checkpoint: CheckpointId,
}

/// Port-owned compare-and-restore request. `expected_current` must match the
/// actual current regular-file revision; on mismatch the port returns
/// `Conflict` without changing the file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreRequest {
    pub checkpoint: CheckpointId,
    pub binding: CaptureBinding,
    pub expected_current: FileRevision,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreAck {
    pub checkpoint: CheckpointId,
    pub binding: CaptureBinding,
    pub restored: FileRevision,
}

/// Trusted host-side storage and atomic filesystem adapter.
///
/// `capture` must persist the pre-edit regular-file state (or absence) before
/// returning `CaptureAck`, or fail. `compare_and_restore` must atomically
/// verify the exact current revision and restore the captured pre-state; a
/// mismatch returns `Conflict` without writing. Any ambiguous attempt must
/// return `Uncertain`.
pub trait CheckpointPort {
    fn capture(&mut self, request: &CaptureRequest) -> Result<CaptureAck, CheckpointError>;
    fn compare_and_restore(
        &mut self,
        request: &RestoreRequest,
    ) -> Result<RestoreAck, CheckpointError>;
}

/// Trusted workspace adapter. Planning reads a bound regular file or absence;
/// commit compares the same pre-image and exact proposed post-image at the
/// filesystem boundary, returning a conflict rather than overwriting a race.
pub trait TrackedMutationPort: CheckpointPort + Send {
    fn plan(
        &mut self,
        call: &ToolCall,
        context: &ToolContext,
    ) -> Result<CaptureRequest, CheckpointError>;
    fn compare_and_apply(
        &mut self,
        call: &ToolCall,
        context: &ToolContext,
        ack: &CaptureAck,
    ) -> ToolOutcome;
}

/// Wrap the actual write, not a model proposal. Concurrent callers fail
/// closed rather than waiting on snapshot I/O beyond their tool deadline.
pub fn tracked_mutation<P: TrackedMutationPort + 'static>(
    spec: ToolSpec,
    workspace: std::sync::Arc<std::sync::Mutex<(CheckpointTracker, P)>>,
) -> ToolRegistration {
    ToolRegistration::mutation(std::sync::Arc::new(Tracked { spec, workspace }))
}

struct Tracked<P> {
    spec: ToolSpec,
    workspace: std::sync::Arc<std::sync::Mutex<(CheckpointTracker, P)>>,
}

impl<P: TrackedMutationPort> ToolPort for Tracked<P> {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        let denied = || {
            ToolOutcome::new(
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                Evidence::HostObserved,
                "tracked mutation was not admitted",
                false,
            )
            .expect("static refusal")
        };
        if call.tool() != self.spec.id()
            || context.run() != Some(call.run())
            || context.check_active().is_err()
        {
            return denied();
        }
        let Some(session) = context.session() else {
            return denied();
        };
        let Ok(mut guard) = self.workspace.try_lock() else {
            return denied();
        };
        let (tracker, port) = &mut *guard;
        let Ok(request) = port.plan(call, context) else {
            return denied();
        };
        let binding = &request.binding;
        if binding.session != session.as_str()
            || binding.run != call.run().as_str()
            || binding.call != call.call().as_str()
            || !nxa_permissions::file_scope_matches(
                context.scope().as_str(),
                std::path::Path::new(&binding.path),
            )
            || tracker.captures.values().any(|r| {
                r.binding.session == binding.session
                    && r.binding.run == binding.run
                    && r.binding.call == binding.call
            })
        {
            return denied();
        }
        let Ok(ack) = tracker.capture_before_mutation(port, request) else {
            return denied();
        };
        if context.check_active().is_err() {
            // Capture succeeded but apply was not attempted. Keep that
            // distinction explicit so this capture is neither retried nor
            // restored as if the mutation had reached the workspace.
            if let Some(record) = tracker.captures.get_mut(&ack.checkpoint) {
                record.state = CheckpointState::NotApplied;
            }
            return denied();
        }
        let outcome = port.compare_and_apply(call, context, &ack);
        match outcome.effect() {
            EffectState::KnownApplied => {}
            EffectState::NotStarted | EffectState::KnownNotApplied => {
                if let Some(record) = tracker.captures.get_mut(&ack.checkpoint) {
                    record.state = CheckpointState::NotApplied;
                }
            }
            EffectState::Unknown => {
                if let Some(record) = tracker.captures.get_mut(&ack.checkpoint) {
                    record.state = CheckpointState::Uncertain;
                }
                let _ = tracker.record_gap(call.call().as_str(), GapKind::UncertainEffect);
            }
        }
        outcome
    }
}

/// Engine-produced authorization for one exact captured file restore. It is
/// distinct from a capture acknowledgement; construct it only after the host's
/// separate restore authorization succeeds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreGrant {
    checkpoint: CheckpointId,
    binding: CaptureBinding,
    expected_after: FileRevision,
    expires_at_ms: u64,
}

impl RestoreGrant {
    pub fn new(
        checkpoint: CheckpointId,
        binding: CaptureBinding,
        expected_after: FileRevision,
        expires_at_ms: u64,
    ) -> Result<Self, CheckpointError> {
        binding.validate()?;
        if !expected_after.valid() || expires_at_ms == 0 {
            return Err(CheckpointError::Invalid);
        }
        Ok(Self {
            checkpoint,
            binding,
            expected_after,
            expires_at_ms,
        })
    }

    #[must_use]
    pub fn checkpoint(&self) -> &CheckpointId {
        &self.checkpoint
    }

    #[must_use]
    pub fn binding(&self) -> &CaptureBinding {
        &self.binding
    }

    #[must_use]
    pub fn expected_after(&self) -> &FileRevision {
        &self.expected_after
    }

    #[must_use]
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckpointState {
    Captured,
    NotApplied,
    Restored,
    Uncertain,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckpointRecord {
    pub binding: CaptureBinding,
    pub expected_after: FileRevision,
    pub checkpoint: CheckpointId,
    pub state: CheckpointState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GapKind {
    ShellWrite,
    IrreversibleEffect,
    UncertainEffect,
}

impl GapKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ShellWrite => "shell-write",
            Self::IrreversibleEffect => "irreversible-effect",
            Self::UncertainEffect => "uncertain-effect",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverageGap {
    pub call: String,
    pub kind: GapKind,
}

/// Per-run bounded capture acknowledgements and disclosed non-file gaps.
pub struct CheckpointTracker {
    captures: BTreeMap<CheckpointId, CheckpointRecord>,
    gaps: Vec<CoverageGap>,
    gaps_truncated: bool,
}

impl Default for CheckpointTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CheckpointTracker {
    #[must_use]
    pub fn new() -> Self {
        Self {
            captures: BTreeMap::new(),
            gaps: Vec::new(),
            gaps_truncated: false,
        }
    }

    /// Requires a successful, exactly bound capture acknowledgement before a
    /// tracked mutation may proceed. The same exact request is idempotent
    /// while captured; terminal post-capture states refuse reuse, and a changed
    /// revision or expected post-state on the same slot conflicts.
    pub fn capture_before_mutation(
        &mut self,
        port: &mut impl CheckpointPort,
        request: CaptureRequest,
    ) -> Result<CaptureAck, CheckpointError> {
        request.validate()?;
        if let Some(existing) = self
            .captures
            .values()
            .find(|record| record.binding.same_slot(&request.binding))
        {
            if existing.binding == request.binding
                && existing.expected_after == request.expected_after
            {
                return match existing.state {
                    CheckpointState::Captured => Ok(CaptureAck {
                        binding: existing.binding.clone(),
                        expected_after: existing.expected_after.clone(),
                        checkpoint: existing.checkpoint.clone(),
                    }),
                    CheckpointState::NotApplied | CheckpointState::Restored => {
                        Err(CheckpointError::Conflict)
                    }
                    CheckpointState::Uncertain => Err(CheckpointError::Uncertain),
                };
            }
            return Err(CheckpointError::Conflict);
        }
        if self.captures.len() >= MAX_CAPTURES {
            return Err(CheckpointError::Limit);
        }
        let ack = port.capture(&request)?;
        if ack.binding != request.binding
            || ack.expected_after != request.expected_after
            || self.captures.contains_key(&ack.checkpoint)
        {
            return Err(CheckpointError::InvalidAck);
        }
        self.captures.insert(
            ack.checkpoint.clone(),
            CheckpointRecord {
                binding: request.binding,
                expected_after: request.expected_after,
                checkpoint: ack.checkpoint.clone(),
                state: CheckpointState::Captured,
            },
        );
        Ok(ack)
    }

    /// Performs one separately authorized regular-file restore through the
    /// atomic port. Expired/mismatched grants are refused before the port is
    /// called; conflicts never overwrite, and ambiguous outcomes are retained
    /// as `Uncertain` without blind retry.
    pub fn restore(
        &mut self,
        port: &mut impl CheckpointPort,
        grant: &RestoreGrant,
        now_ms: u64,
    ) -> Result<RestoreAck, CheckpointError> {
        if now_ms >= grant.expires_at_ms {
            return Err(CheckpointError::Forbidden);
        }
        let record = self
            .captures
            .get(&grant.checkpoint)
            .ok_or(CheckpointError::Forbidden)?;
        if record.binding != grant.binding || record.expected_after != grant.expected_after {
            return Err(CheckpointError::Forbidden);
        }
        match record.state {
            CheckpointState::Captured => {}
            CheckpointState::NotApplied | CheckpointState::Restored => {
                return Err(CheckpointError::Conflict);
            }
            CheckpointState::Uncertain => return Err(CheckpointError::Uncertain),
        }
        let request = RestoreRequest {
            checkpoint: grant.checkpoint.clone(),
            binding: record.binding.clone(),
            expected_current: record.expected_after.clone(),
        };
        let expected_restored = record.binding.revision.clone();
        match port.compare_and_restore(&request) {
            Ok(ack) => {
                if ack.checkpoint != request.checkpoint
                    || ack.binding != request.binding
                    || ack.restored != expected_restored
                {
                    if let Some(record) = self.captures.get_mut(&grant.checkpoint) {
                        record.state = CheckpointState::Uncertain;
                    }
                    return Err(CheckpointError::Uncertain);
                }
                if let Some(record) = self.captures.get_mut(&grant.checkpoint) {
                    record.state = CheckpointState::Restored;
                }
                Ok(ack)
            }
            Err(CheckpointError::Conflict) => Err(CheckpointError::Conflict),
            Err(error) => {
                if let Some(record) = self.captures.get_mut(&grant.checkpoint) {
                    record.state = CheckpointState::Uncertain;
                }
                Err(error)
            }
        }
    }

    /// Records a coverage limitation such as shell writes or irreversible or
    /// uncertain effects. Identical disclosures are deduplicated.
    pub fn record_gap(
        &mut self,
        call: impl Into<String>,
        kind: GapKind,
    ) -> Result<(), CheckpointError> {
        let call = call.into();
        if !valid_binding_id(&call) {
            return Err(CheckpointError::Invalid);
        }
        if self
            .gaps
            .iter()
            .any(|gap| gap.call == call && gap.kind == kind)
        {
            return Ok(());
        }
        if self.gaps.len() >= MAX_GAPS {
            self.gaps_truncated = true;
            return Err(CheckpointError::Limit);
        }
        self.gaps.push(CoverageGap { call, kind });
        Ok(())
    }

    /// Whether a distinct coverage gap was dropped after reaching the bound.
    #[must_use]
    pub fn gaps_truncated(&self) -> bool {
        self.gaps_truncated
    }

    #[must_use]
    pub fn checkpoint(&self, id: &CheckpointId) -> Option<&CheckpointRecord> {
        self.captures.get(id)
    }

    pub fn captures(&self) -> impl Iterator<Item = &CheckpointRecord> {
        self.captures.values()
    }

    #[must_use]
    pub fn gaps(&self) -> &[CoverageGap] {
        &self.gaps
    }
}

fn valid_binding_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_BINDING_ID_BYTES
        && value.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(all(test, unix))]
mod file_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_core::CancellationToken;

    #[derive(Default)]
    struct FakePort {
        next: u64,
        captures: BTreeMap<CheckpointId, CaptureRequest>,
        current: BTreeMap<String, FileRevision>,
        capture_calls: usize,
        restore_calls: usize,
        fail_capture: Option<CheckpointError>,
        restore_error: Option<CheckpointError>,
        corrupt_capture_ack: bool,
        corrupt_restore_ack: bool,
        apply_effect: Option<EffectState>,
        cancel_on_capture: Option<CancellationToken>,
    }

    impl FakePort {
        fn mutate(&mut self, request: &CaptureRequest) {
            self.current
                .insert(request.binding.path.clone(), request.expected_after.clone());
        }
    }

    impl CheckpointPort for FakePort {
        fn capture(&mut self, request: &CaptureRequest) -> Result<CaptureAck, CheckpointError> {
            self.capture_calls += 1;
            if let Some(error) = self.fail_capture {
                return Err(error);
            }
            self.next += 1;
            let checkpoint = CheckpointId::new(format!("cp-{}", self.next)).unwrap();
            self.captures.insert(checkpoint.clone(), request.clone());
            if let Some(cancel) = self.cancel_on_capture.take() {
                cancel.cancel();
            }
            let mut ack = CaptureAck {
                binding: request.binding.clone(),
                expected_after: request.expected_after.clone(),
                checkpoint,
            };
            if self.corrupt_capture_ack {
                ack.binding.path = "wrong-path".into();
            }
            Ok(ack)
        }

        fn compare_and_restore(
            &mut self,
            request: &RestoreRequest,
        ) -> Result<RestoreAck, CheckpointError> {
            self.restore_calls += 1;
            if let Some(error) = self.restore_error {
                return Err(error);
            }
            let saved = self
                .captures
                .get(&request.checkpoint)
                .ok_or(CheckpointError::Forbidden)?;
            if saved.binding != request.binding || saved.expected_after != request.expected_current
            {
                return Err(CheckpointError::Conflict);
            }
            let actual = self
                .current
                .get(&request.binding.path)
                .unwrap_or(&request.binding.revision);
            if actual != &request.expected_current {
                return Err(CheckpointError::Conflict);
            }
            self.current.insert(
                request.binding.path.clone(),
                request.binding.revision.clone(),
            );
            let mut ack = RestoreAck {
                checkpoint: request.checkpoint.clone(),
                binding: request.binding.clone(),
                restored: request.binding.revision.clone(),
            };
            if self.corrupt_restore_ack {
                ack.restored = FileRevision::Present("wrong-revision".into());
            }
            Ok(ack)
        }
    }

    fn binding(revision: FileRevision) -> CaptureBinding {
        CaptureBinding::new(
            "session-one",
            "run-one",
            "call-one",
            "/workspace/file.txt",
            revision,
        )
        .unwrap()
    }

    fn grant(ack: &CaptureAck) -> RestoreGrant {
        RestoreGrant::new(
            ack.checkpoint.clone(),
            ack.binding.clone(),
            ack.expected_after.clone(),
            500,
        )
        .unwrap()
    }

    impl TrackedMutationPort for FakePort {
        fn plan(
            &mut self,
            _: &ToolCall,
            _: &ToolContext,
        ) -> Result<CaptureRequest, CheckpointError> {
            Ok(CaptureRequest {
                binding: binding(FileRevision::Absent),
                expected_after: FileRevision::Present("new".into()),
            })
        }

        fn compare_and_apply(
            &mut self,
            _: &ToolCall,
            _: &ToolContext,
            ack: &CaptureAck,
        ) -> ToolOutcome {
            if let Some(effect) = self.apply_effect
                && effect != EffectState::KnownApplied
            {
                let (status, evidence, message) = match effect {
                    EffectState::NotStarted => (
                        ExecutionStatus::Denied,
                        Evidence::HostObserved,
                        "not started",
                    ),
                    EffectState::KnownNotApplied => (
                        ExecutionStatus::Failed,
                        Evidence::HostObserved,
                        "known not applied",
                    ),
                    EffectState::Unknown => {
                        (ExecutionStatus::Failed, Evidence::Uncertain, "unknown")
                    }
                    EffectState::KnownApplied => unreachable!("filtered above"),
                };
                return ToolOutcome::new(status, effect, evidence, message, false).unwrap();
            }
            let request = self
                .captures
                .get(&ack.checkpoint)
                .expect("capture before write")
                .clone();
            assert_eq!(request.binding, ack.binding);
            self.mutate(&request);
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                "written",
                false,
            )
            .unwrap()
        }
    }

    #[test]
    fn registered_mutation_requires_exact_ack_before_write_and_never_replays() {
        use nxa_core::{ApprovedScope, CallId, NormalizedArgs, RunId, SessionId, ToolId, TurnId};
        use std::sync::{Arc, Mutex};
        let workspace = Arc::new(Mutex::new((CheckpointTracker::new(), FakePort::default())));
        let id = ToolId::new("host_write", nxa_core::M0_REVISION).unwrap();
        let tool = tracked_mutation(
            ToolSpec::new(id.clone(), "tracked write", r#"{"type":"object"}"#).unwrap(),
            workspace.clone(),
        );
        let run = RunId::new("run-one").unwrap();
        let call = ToolCall::new(
            run.clone(),
            TurnId::new("turn-one").unwrap(),
            CallId::new("call-one").unwrap(),
            id,
            NormalizedArgs::new("{}").unwrap(),
        );
        let context = ToolContext::new(
            256,
            std::time::Duration::ZERO,
            false,
            ApprovedScope::new("path:/workspace/file.txt").unwrap(),
        )
        .unwrap()
        .with_source_scope(SessionId::new("session-one").unwrap(), run);
        let invoke = || tool.port().execute(&call, &context);
        workspace.lock().unwrap().1.corrupt_capture_ack = true;
        assert_eq!(invoke().effect(), EffectState::NotStarted);
        assert!(workspace.lock().unwrap().1.current.is_empty());
        workspace.lock().unwrap().1.corrupt_capture_ack = false;
        assert_eq!(invoke().effect(), EffectState::KnownApplied);
        assert_eq!(invoke().effect(), EffectState::NotStarted);
        assert_eq!(workspace.lock().unwrap().1.capture_calls, 2);
    }

    #[test]
    fn capture_requires_exact_ack_and_is_idempotent_per_mutation() {
        let mut tracker = CheckpointTracker::new();
        let mut port = FakePort::default();
        let request = CaptureRequest {
            binding: binding(FileRevision::Present("rev-1".into())),
            expected_after: FileRevision::Present("rev-2".into()),
        };

        port.fail_capture = Some(CheckpointError::Unavailable);
        assert_eq!(
            tracker
                .capture_before_mutation(&mut port, request.clone())
                .unwrap_err(),
            CheckpointError::Unavailable
        );
        assert_eq!(tracker.captures().count(), 0);

        port.fail_capture = None;
        port.corrupt_capture_ack = true;
        assert_eq!(
            tracker
                .capture_before_mutation(&mut port, request.clone())
                .unwrap_err(),
            CheckpointError::InvalidAck
        );
        assert_eq!(tracker.captures().count(), 0);

        port.corrupt_capture_ack = false;
        let ack = tracker
            .capture_before_mutation(&mut port, request.clone())
            .unwrap();
        let calls = port.capture_calls;
        let duplicate = tracker
            .capture_before_mutation(&mut port, request.clone())
            .unwrap();
        assert_eq!(duplicate, ack);
        assert_eq!(port.capture_calls, calls, "exact retry reuses the ack");

        let changed = CaptureRequest {
            binding: binding(FileRevision::Present("rev-other".into())),
            expected_after: FileRevision::Present("rev-2".into()),
        };
        assert_eq!(
            tracker
                .capture_before_mutation(&mut port, changed)
                .unwrap_err(),
            CheckpointError::Conflict
        );
        assert_eq!(port.capture_calls, calls);
        assert_eq!(
            tracker.checkpoint(&ack.checkpoint).unwrap().state,
            CheckpointState::Captured
        );
    }

    #[test]
    fn capture_acknowledges_absence_for_new_files_and_bounds_count() {
        let mut tracker = CheckpointTracker::new();
        let mut port = FakePort::default();
        let new_file = CaptureRequest {
            binding: binding(FileRevision::Absent),
            expected_after: FileRevision::Present("new-rev".into()),
        };
        let ack = tracker
            .capture_before_mutation(&mut port, new_file)
            .unwrap();
        assert_eq!(ack.binding.revision, FileRevision::Absent);

        for index in 1..MAX_CAPTURES {
            let request = CaptureRequest {
                binding: CaptureBinding::new(
                    "session-one",
                    "run-one",
                    format!("call-{index}"),
                    format!("/workspace/file-{index}.txt"),
                    FileRevision::Present(format!("rev-{index}")),
                )
                .unwrap(),
                expected_after: FileRevision::Absent,
            };
            tracker.capture_before_mutation(&mut port, request).unwrap();
        }
        let calls = port.capture_calls;
        let over = CaptureRequest {
            binding: CaptureBinding::new(
                "session-one",
                "run-one",
                "overflow",
                "/workspace/overflow",
                FileRevision::Present("over".into()),
            )
            .unwrap(),
            expected_after: FileRevision::Present("after".into()),
        };
        assert_eq!(
            tracker
                .capture_before_mutation(&mut port, over)
                .unwrap_err(),
            CheckpointError::Limit
        );
        assert_eq!(port.capture_calls, calls);
    }

    #[test]
    fn restore_requires_separate_exact_grant_and_detects_conflicts() {
        let mut tracker = CheckpointTracker::new();
        let mut port = FakePort::default();
        let request = CaptureRequest {
            binding: binding(FileRevision::Present("rev-1".into())),
            expected_after: FileRevision::Present("rev-2".into()),
        };
        let ack = tracker
            .capture_before_mutation(&mut port, request.clone())
            .unwrap();
        port.mutate(&request);
        let grant = grant(&ack);

        let wrong_checkpoint = RestoreGrant::new(
            CheckpointId::new("cp-other").unwrap(),
            grant.binding().clone(),
            grant.expected_after().clone(),
            500,
        )
        .unwrap();
        assert_eq!(
            tracker
                .restore(&mut port, &wrong_checkpoint, 100)
                .unwrap_err(),
            CheckpointError::Forbidden
        );
        assert_eq!(
            tracker.restore(&mut port, &grant, 500).unwrap_err(),
            CheckpointError::Forbidden,
            "expired grants do not reach the port"
        );
        assert_eq!(port.restore_calls, 0);

        port.current.insert(
            "/workspace/file.txt".into(),
            FileRevision::Present("user-edit".into()),
        );
        assert_eq!(
            tracker.restore(&mut port, &grant, 100).unwrap_err(),
            CheckpointError::Conflict
        );
        assert_eq!(
            port.current.get("/workspace/file.txt"),
            Some(&FileRevision::Present("user-edit".into())),
            "conflict never overwrites"
        );
        assert_eq!(
            tracker.checkpoint(&ack.checkpoint).unwrap().state,
            CheckpointState::Captured
        );

        port.mutate(&request);
        let restored = tracker.restore(&mut port, &grant, 101).unwrap();
        assert_eq!(restored.restored, FileRevision::Present("rev-1".into()));
        assert_eq!(
            port.current.get("/workspace/file.txt"),
            Some(&FileRevision::Present("rev-1".into()))
        );
        assert_eq!(
            tracker.checkpoint(&ack.checkpoint).unwrap().state,
            CheckpointState::Restored
        );
        assert_eq!(
            tracker.restore(&mut port, &grant, 102).unwrap_err(),
            CheckpointError::Conflict
        );
    }

    #[test]
    fn restore_tracks_new_file_and_detects_uncertain_outcomes() {
        let mut tracker = CheckpointTracker::new();
        let mut port = FakePort::default();
        let request = CaptureRequest {
            binding: binding(FileRevision::Absent),
            expected_after: FileRevision::Present("created".into()),
        };
        let ack = tracker
            .capture_before_mutation(&mut port, request.clone())
            .unwrap();
        port.mutate(&request);
        let restore = grant(&ack);
        port.corrupt_restore_ack = true;
        assert_eq!(
            tracker.restore(&mut port, &restore, 100).unwrap_err(),
            CheckpointError::Uncertain
        );
        assert_eq!(
            tracker.checkpoint(&ack.checkpoint).unwrap().state,
            CheckpointState::Uncertain
        );
        assert_eq!(
            tracker.restore(&mut port, &restore, 101).unwrap_err(),
            CheckpointError::Uncertain,
            "an uncertain restore is not blindly retried"
        );
        assert_eq!(port.restore_calls, 1);

        let mut tracker = CheckpointTracker::new();
        let mut port = FakePort::default();
        let ack = tracker.capture_before_mutation(&mut port, request).unwrap();
        port.corrupt_restore_ack = false;
        port.restore_error = Some(CheckpointError::Unavailable);
        assert_eq!(
            tracker.restore(&mut port, &grant(&ack), 100).unwrap_err(),
            CheckpointError::Unavailable
        );
        assert_eq!(
            tracker.checkpoint(&ack.checkpoint).unwrap().state,
            CheckpointState::Uncertain
        );
    }

    #[test]
    fn records_bounded_shell_and_uncertain_gaps() {
        let mut tracker = CheckpointTracker::new();
        tracker.record_gap("shell-1", GapKind::ShellWrite).unwrap();
        tracker.record_gap("shell-1", GapKind::ShellWrite).unwrap();
        tracker
            .record_gap("effect-1", GapKind::UncertainEffect)
            .unwrap();
        assert_eq!(tracker.gaps().len(), 2);
        assert_eq!(tracker.gaps()[0].kind.as_str(), "shell-write");
        assert_eq!(tracker.gaps()[1].kind, GapKind::UncertainEffect);
        tracker
            .record_gap("publish", GapKind::IrreversibleEffect)
            .unwrap();
        assert_eq!(tracker.gaps()[2].kind.as_str(), "irreversible-effect");
        assert!(!tracker.gaps_truncated());
        assert_eq!(
            tracker
                .record_gap("bad id", GapKind::ShellWrite)
                .unwrap_err(),
            CheckpointError::Invalid
        );
        for index in 3..MAX_GAPS {
            tracker
                .record_gap(format!("effect-{index}"), GapKind::UncertainEffect)
                .unwrap();
        }
        assert_eq!(tracker.gaps().len(), MAX_GAPS);
        assert!(!tracker.gaps_truncated());
        tracker.record_gap("shell-1", GapKind::ShellWrite).unwrap();
        assert!(
            !tracker.gaps_truncated(),
            "duplicate known gaps are not overflow"
        );
        assert_eq!(
            tracker.record_gap("overflow", GapKind::ShellWrite),
            Err(CheckpointError::Limit)
        );
        assert!(tracker.gaps_truncated());
        assert_eq!(tracker.gaps().len(), MAX_GAPS);
    }

    fn tracked_fixture(
        workspace: &std::sync::Arc<std::sync::Mutex<(CheckpointTracker, FakePort)>>,
    ) -> (ToolRegistration, ToolCall, ToolContext) {
        use nxa_core::{ApprovedScope, CallId, NormalizedArgs, RunId, SessionId, ToolId, TurnId};
        let id = ToolId::new("host_write", nxa_core::M0_REVISION).unwrap();
        let tool = tracked_mutation(
            ToolSpec::new(id.clone(), "tracked write", r#"{"type":"object"}"#).unwrap(),
            std::sync::Arc::clone(workspace),
        );
        let run = RunId::new("run-one").unwrap();
        let call = ToolCall::new(
            run.clone(),
            TurnId::new("turn-one").unwrap(),
            CallId::new("call-one").unwrap(),
            id,
            NormalizedArgs::new("{}").unwrap(),
        );
        let context = ToolContext::new(
            256,
            std::time::Duration::ZERO,
            false,
            ApprovedScope::new("path:/workspace/file.txt").unwrap(),
        )
        .unwrap()
        .with_source_scope(SessionId::new("session-one").unwrap(), run);
        (tool, call, context)
    }

    #[test]
    fn not_applied_apply_outcomes_refuse_retry_and_restore() {
        for effect in [EffectState::NotStarted, EffectState::KnownNotApplied] {
            let workspace = std::sync::Arc::new(std::sync::Mutex::new((
                CheckpointTracker::new(),
                FakePort::default(),
            )));
            workspace.lock().unwrap().1.apply_effect = Some(effect);
            let (tool, call, context) = tracked_fixture(&workspace);
            let outcome = tool.port().execute(&call, &context);
            assert_eq!(outcome.effect(), effect);
            let retry = tool.port().execute(&call, &context);
            assert_eq!(retry.effect(), EffectState::NotStarted);
            let mut guard = workspace.lock().unwrap();
            let record = guard.0.captures().next().expect("captured record").clone();
            assert_eq!(record.state, CheckpointState::NotApplied);
            assert!(guard.1.current.is_empty());
            assert_eq!(guard.1.capture_calls, 1);
            let request = guard
                .1
                .captures
                .get(&record.checkpoint)
                .expect("port capture")
                .clone();
            let grant = RestoreGrant::new(
                record.checkpoint.clone(),
                record.binding.clone(),
                record.expected_after.clone(),
                500,
            )
            .unwrap();
            let (tracker, port) = &mut *guard;
            assert_eq!(
                tracker.capture_before_mutation(port, request).unwrap_err(),
                CheckpointError::Conflict
            );
            assert_eq!(
                tracker.restore(port, &grant, 10).unwrap_err(),
                CheckpointError::Conflict
            );
            assert_eq!(
                tracker.checkpoint(&record.checkpoint).unwrap().state,
                CheckpointState::NotApplied
            );
            assert_eq!(port.capture_calls, 1);
            assert_eq!(port.restore_calls, 0);
        }
    }

    #[test]
    fn cancellation_after_capture_marks_not_applied_and_refuses_retry_or_restore() {
        let workspace = std::sync::Arc::new(std::sync::Mutex::new((
            CheckpointTracker::new(),
            FakePort::default(),
        )));
        let token = CancellationToken::new();
        workspace.lock().unwrap().1.cancel_on_capture = Some(token.clone());
        let (tool, call, context) = tracked_fixture(&workspace);
        let context = context.with_control(
            token,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        );
        let outcome = tool.port().execute(&call, &context);
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        let retry = tool.port().execute(&call, &context);
        assert_eq!(retry.effect(), EffectState::NotStarted);
        let mut guard = workspace.lock().unwrap();
        let record = guard.0.captures().next().expect("captured record").clone();
        assert_eq!(record.state, CheckpointState::NotApplied);
        assert!(guard.1.current.is_empty());
        assert_eq!(guard.1.capture_calls, 1);
        let request = guard
            .1
            .captures
            .get(&record.checkpoint)
            .expect("port capture")
            .clone();
        let grant = RestoreGrant::new(
            record.checkpoint.clone(),
            record.binding.clone(),
            record.expected_after.clone(),
            500,
        )
        .unwrap();
        let (tracker, port) = &mut *guard;
        assert_eq!(
            tracker.capture_before_mutation(port, request).unwrap_err(),
            CheckpointError::Conflict
        );
        assert_eq!(
            tracker.restore(port, &grant, 10).unwrap_err(),
            CheckpointError::Conflict
        );
        assert_eq!(port.capture_calls, 1);
        assert_eq!(port.restore_calls, 0);
    }

    #[test]
    fn unknown_apply_marks_uncertain_records_gap_and_refuses_replay() {
        let workspace = std::sync::Arc::new(std::sync::Mutex::new((
            CheckpointTracker::new(),
            FakePort::default(),
        )));
        workspace.lock().unwrap().1.apply_effect = Some(EffectState::Unknown);
        let (tool, call, context) = tracked_fixture(&workspace);
        let outcome = tool.port().execute(&call, &context);
        assert_eq!(outcome.status(), ExecutionStatus::Failed);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
        let retry = tool.port().execute(&call, &context);
        assert_eq!(retry.effect(), EffectState::NotStarted);
        let mut guard = workspace.lock().unwrap();
        let record = guard.0.captures().next().expect("captured record").clone();
        assert_eq!(record.state, CheckpointState::Uncertain);
        assert_eq!(guard.0.gaps().len(), 1);
        assert_eq!(guard.0.gaps()[0].call, "call-one");
        assert_eq!(guard.0.gaps()[0].kind, GapKind::UncertainEffect);
        assert!(!guard.0.gaps_truncated());
        let request = guard
            .1
            .captures
            .get(&record.checkpoint)
            .expect("port capture")
            .clone();
        let grant = RestoreGrant::new(
            record.checkpoint.clone(),
            record.binding.clone(),
            record.expected_after.clone(),
            500,
        )
        .unwrap();
        let (tracker, port) = &mut *guard;
        assert_eq!(
            tracker.capture_before_mutation(port, request).unwrap_err(),
            CheckpointError::Uncertain
        );
        assert_eq!(
            tracker.restore(port, &grant, 10).unwrap_err(),
            CheckpointError::Uncertain
        );
        assert_eq!(port.capture_calls, 1);
        assert_eq!(port.restore_calls, 0);
    }

    #[test]
    fn unknown_apply_gap_overflow_sets_truncation_flag() {
        let mut tracker = CheckpointTracker::new();
        for index in 0..MAX_GAPS {
            tracker
                .record_gap(format!("gap-{index}"), GapKind::ShellWrite)
                .unwrap();
        }
        assert!(!tracker.gaps_truncated());
        let port = FakePort {
            apply_effect: Some(EffectState::Unknown),
            ..FakePort::default()
        };
        let workspace = std::sync::Arc::new(std::sync::Mutex::new((tracker, port)));
        let (tool, call, context) = tracked_fixture(&workspace);
        let outcome = tool.port().execute(&call, &context);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        let guard = workspace.lock().unwrap();
        assert_eq!(guard.0.gaps().len(), MAX_GAPS);
        assert!(guard.0.gaps_truncated());
        assert_eq!(
            guard.0.captures().next().expect("capture").state,
            CheckpointState::Uncertain
        );
    }
}
