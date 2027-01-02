//! Bounded, pure rewind/fork projection over authoritative stored source history.
//!
//! The host supplies validated stored source records, its current logical
//! revision, and a request carrying the revision/source high-water mark the
//! caller observed together with proof that active work settled. This module
//! performs no store I/O, does not mutate records, does not restore grants or
//! replay tools, and never reconstructs from checkpoint messages or host
//! projection artifacts. It returns the retained complete exchanges and the
//! editable user prompt separately.

use std::collections::{HashMap, HashSet};

use nxa_core::provider::ImageInput;
use nxa_core::{
    CallId, EffectState, Evidence, ExecutionStatus, ModelContextItem, RunId, SessionId,
    SourceRecord, ToolOutcome,
};

/// Maximum authoritative records accepted by one projection.
pub const MAX_REWIND_RECORDS: usize = crate::MAX_SOURCE_RECORDS;
/// Maximum total payload bytes accepted by one projection.
pub const MAX_REWIND_BYTES: usize = crate::MAX_STORE_BYTES;

const HOST_PROJECTION_KEYS: [&str; 4] = [
    "nxa-contributions",
    "nxa-derived-memory",
    "nxa-retained-evidence",
    "nxa-context-note",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RewindError {
    EmptyHistory,
    TooManyRecords,
    TooLargeHistory,
    WrongSession,
    ReorderedSequence,
    StaleRevision,
    StaleSourceSequence,
    SettlementUnsettled,
    SettlementMismatch,
    MissingExchangeStart,
    UnknownTarget,
    NotExchangeBoundary,
    TargetNotEditable,
    DuplicateCall,
    UnpairedCall,
    UnpairedResult,
    InvalidCallRun,
    UnsafeDiscardedEffect,
}

impl RewindError {
    /// Stable, content-free diagnostic suitable for a refusal or audit record.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::EmptyHistory => "source history is empty",
            Self::TooManyRecords => "source history exceeds the rewind record bound",
            Self::TooLargeHistory => "source history exceeds the rewind byte bound",
            Self::WrongSession => "source record belongs to another session",
            Self::ReorderedSequence => "source history sequence is reordered or incomplete",
            Self::StaleRevision => "logical revision is stale",
            Self::StaleSourceSequence => "source sequence is stale",
            Self::SettlementUnsettled => "active work is not settled",
            Self::SettlementMismatch => "settlement does not match the observed head",
            Self::MissingExchangeStart => "history does not start at an exchange boundary",
            Self::UnknownTarget => "target source sequence is unknown",
            Self::NotExchangeBoundary => "target is not an exchange boundary",
            Self::TargetNotEditable => "target is not an editable user prompt",
            Self::DuplicateCall => "history repeats a tool call identity",
            Self::UnpairedCall => "history contains an unpaired tool call",
            Self::UnpairedResult => "history contains an unpaired tool result",
            Self::InvalidCallRun => "tool call belongs to another run",
            Self::UnsafeDiscardedEffect => "discarded history contains an uncertain effect",
        }
    }
}

/// Host-confirmed settlement of active work before a rewind or fork cut.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Settlement {
    /// No active run, queued work or owned work remains.
    Idle,
    /// The latest run settled at the current source high-water mark.
    Settled { run: RunId, source_sequence: u64 },
    /// Active work has not been confirmed settled; projection is refused.
    Unsettled,
}

/// Current authoritative store state supplied by the host.
#[derive(Clone, Copy, Debug)]
pub struct StoredHistory<'a> {
    pub logical_revision: u64,
    pub records: &'a [SourceRecord],
}

impl<'a> StoredHistory<'a> {
    #[must_use]
    pub fn new(logical_revision: u64, records: &'a [SourceRecord]) -> Self {
        Self {
            logical_revision,
            records,
        }
    }
}

/// Rewind/fork selection and optimistic-concurrency expectation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RewindRequest {
    /// Source sequence of the user prompt to return as an editable draft.
    pub target_source_sequence: u64,
    /// Logical revision observed by the requester.
    pub expected_logical_revision: u64,
    /// Source high-water mark observed by the requester.
    pub expected_source_sequence: u64,
    /// Host-confirmed settlement before the cut.
    pub settlement: Settlement,
}

impl RewindRequest {
    #[must_use]
    pub fn new(
        target_source_sequence: u64,
        expected_logical_revision: u64,
        expected_source_sequence: u64,
        settlement: Settlement,
    ) -> Self {
        Self {
            target_source_sequence,
            expected_logical_revision,
            expected_source_sequence,
            settlement,
        }
    }
}

/// User prompt returned separately from retained history for composer editing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditablePrompt {
    pub source_sequence: u64,
    pub text: String,
    pub images: Vec<ImageInput>,
}

impl EditablePrompt {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.images.is_empty()
    }
}

/// Retained authoritative history and the separate editable prompt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RewindProjection {
    pub session: SessionId,
    pub logical_revision: u64,
    pub retained_through_source_sequence: Option<u64>,
    pub retained_history: Vec<ModelContextItem>,
    pub editable_prompt: EditablePrompt,
}

fn is_unsafe_effect(outcome: &ToolOutcome) -> bool {
    outcome.effect() == EffectState::Unknown
        || outcome.evidence() == Evidence::Uncertain
        || matches!(
            outcome.status(),
            ExecutionStatus::Cancelled | ExecutionStatus::TimedOut | ExecutionStatus::Interrupted
        )
}

pub(crate) fn is_host_projection(item: &ModelContextItem) -> bool {
    matches!(
        item,
        ModelContextItem::AssistantText { item_key, .. }
            if HOST_PROJECTION_KEYS.contains(&item_key.as_str())
    )
}

/// Called with the source writer lease and exclusive admission held. The
/// original remains recoverable even if publishing the branch is interrupted.
pub fn fork_before(
    store: &mut dyn nxa_core::SessionStore,
    source: &SessionId,
    destination: &SessionId,
    request: &RewindRequest,
) -> Result<EditablePrompt, nxa_core::AgentError> {
    if source == destination {
        return Err(crate::store_error("a branch needs a fresh identity"));
    }
    let history = crate::recover_session(store, source)?;
    let cp = history.checkpoint();
    let records = history.source_records();
    let projected = project_rewind(StoredHistory::new(cp.logical_revision(), records), request)
        .map_err(|error| crate::store_error(error.message()))?;
    let checkpoint = nxa_core::SessionCheckpoint::new(
        destination.clone(),
        cp.format_revision(),
        1,
        vec![],
        cp.profile(),
    )?;
    let retained = records
        .iter()
        .take_while(|r| r.sequence() < request.target_source_sequence)
        .filter(|r| !is_host_projection(r.item()))
        .enumerate()
        .map(|(index, record)| {
            SourceRecord::new(
                destination.clone(),
                index as u64 + 1,
                record.run().clone(),
                record.item().clone(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    store.create_branch(&checkpoint, &retained)?;
    Ok(projected.editable_prompt)
}

fn editable_prompt(
    record: &SourceRecord,
    item: &ModelContextItem,
) -> Result<EditablePrompt, RewindError> {
    match item {
        ModelContextItem::UserText(text) => Ok(EditablePrompt {
            source_sequence: record.sequence(),
            text: text.as_str().to_owned(),
            images: Vec::new(),
        }),
        ModelContextItem::UserImage { text, images } => Ok(EditablePrompt {
            source_sequence: record.sequence(),
            text: text
                .as_ref()
                .map_or_else(String::new, |value| value.as_str().to_owned()),
            images: images.clone(),
        }),
        item if item.starts_exchange() => Err(RewindError::TargetNotEditable),
        _ => Err(RewindError::NotExchangeBoundary),
    }
}

/// Validates complete exchange boundaries and projects the prefix before the
/// selected editable prompt. The target and all later exchanges are discarded;
/// host projection artifacts are omitted from reconstructed history. Tool
/// results with uncertain, interrupted or cancelled effects cannot be cut off.
pub fn project_rewind(
    stored: StoredHistory<'_>,
    request: &RewindRequest,
) -> Result<RewindProjection, RewindError> {
    let records = stored.records;
    if records.is_empty() {
        return Err(RewindError::EmptyHistory);
    }
    if records.len() > MAX_REWIND_RECORDS {
        return Err(RewindError::TooManyRecords);
    }
    if stored.logical_revision != request.expected_logical_revision {
        return Err(RewindError::StaleRevision);
    }

    let mut payload_bytes = 0usize;
    for record in records {
        payload_bytes = payload_bytes.saturating_add(record.item().payload_bytes());
        if payload_bytes > MAX_REWIND_BYTES {
            return Err(RewindError::TooLargeHistory);
        }
    }

    let session = records[0].session();
    let mut expected_sequence = 1u64;
    for record in records {
        if record.session() != session {
            return Err(RewindError::WrongSession);
        }
        if record.sequence() != expected_sequence {
            return Err(RewindError::ReorderedSequence);
        }
        expected_sequence = expected_sequence
            .checked_add(1)
            .ok_or(RewindError::ReorderedSequence)?;
    }
    let last = records.last().ok_or(RewindError::EmptyHistory)?;
    if last.sequence() != request.expected_source_sequence {
        return Err(RewindError::StaleSourceSequence);
    }
    match &request.settlement {
        Settlement::Unsettled => return Err(RewindError::SettlementUnsettled),
        Settlement::Idle => {}
        Settlement::Settled {
            run,
            source_sequence,
        } => {
            if *source_sequence != last.sequence() || last.run() != run {
                return Err(RewindError::SettlementMismatch);
            }
        }
    }

    if !records[0].item().starts_exchange() {
        return Err(RewindError::MissingExchangeStart);
    }
    let target_index = records
        .iter()
        .position(|record| record.sequence() == request.target_source_sequence)
        .ok_or(RewindError::UnknownTarget)?;
    if !records[target_index].item().starts_exchange() {
        return Err(RewindError::NotExchangeBoundary);
    }
    if !matches!(
        records[target_index].item(),
        ModelContextItem::UserText(_) | ModelContextItem::UserImage { .. }
    ) {
        return Err(RewindError::TargetNotEditable);
    }

    let mut seen_calls: HashSet<CallId> = HashSet::new();
    let mut pending = HashMap::new();
    let mut retained_history = Vec::new();
    let mut retained_through = None;
    let mut prompt = None;
    for (index, record) in records.iter().enumerate() {
        let item = record.item();
        if index != 0 && item.starts_exchange() && !pending.is_empty() {
            return Err(RewindError::UnpairedCall);
        }
        match item {
            ModelContextItem::AssistantCall { call, .. } => {
                if call.run() != record.run() {
                    return Err(RewindError::InvalidCallRun);
                }
                if !seen_calls.insert(call.call().clone()) {
                    return Err(RewindError::DuplicateCall);
                }
                pending.insert(call.call(), record);
            }
            ModelContextItem::AssistantDeniedCall { call, .. } => {
                if !seen_calls.insert(call.clone()) {
                    return Err(RewindError::DuplicateCall);
                }
                pending.insert(call, record);
            }
            ModelContextItem::ToolResult {
                call,
                outcome,
                item_key,
                provider_ref,
                tool,
            } => {
                let Some(origin) = pending.remove(call) else {
                    return Err(RewindError::UnpairedResult);
                };
                let paired = match origin.item() {
                    ModelContextItem::AssistantCall {
                        call,
                        item_key: key,
                        provider_ref: reference,
                        ..
                    } => key == item_key && reference == provider_ref && call.tool() == tool,
                    ModelContextItem::AssistantDeniedCall { candidate, .. } => {
                        candidate.item_key() == item_key.as_str()
                            && candidate.provider_ref() == provider_ref.as_str()
                            && outcome.status() == ExecutionStatus::Denied
                    }
                    _ => false,
                };
                if !paired || origin.run() != record.run() {
                    return Err(RewindError::UnpairedResult);
                }
                if index >= target_index && is_unsafe_effect(outcome) {
                    return Err(RewindError::UnsafeDiscardedEffect);
                }
            }
            _ => {}
        }
        if index == target_index {
            prompt = Some(editable_prompt(record, item)?);
        } else if index < target_index && !is_host_projection(item) {
            retained_history.push(item.clone());
            retained_through = Some(record.sequence());
        }
    }
    if !pending.is_empty() {
        return Err(RewindError::UnpairedCall);
    }
    let editable_prompt = prompt.ok_or(RewindError::UnknownTarget)?;
    Ok(RewindProjection {
        session: session.clone(),
        logical_revision: stored.logical_revision,
        retained_through_source_sequence: retained_through,
        retained_history,
        editable_prompt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_core::provider::{ChildCompletion, ChildStatus, ImageInput};
    use nxa_core::{
        CallId, EffectState, Evidence, ExecutionStatus, M0_REVISION, ModelContextItem,
        NormalizedArgs, RequestId, RunId, SessionId, SourceRecord, ToolCall, ToolId, ToolOutcome,
        TurnId,
    };

    fn session() -> SessionId {
        SessionId::new("session-1").expect("session")
    }

    fn run() -> RunId {
        RunId::new("run-1").expect("run")
    }

    fn records(items: Vec<ModelContextItem>) -> Vec<SourceRecord> {
        items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                SourceRecord::new(session(), index as u64 + 1, run(), item).expect("source record")
            })
            .collect()
    }

    fn user(text: &str) -> ModelContextItem {
        ModelContextItem::user_text(text).expect("user prompt")
    }

    fn assistant(text: &str) -> ModelContextItem {
        ModelContextItem::assistant_text("item-assistant", text).expect("assistant text")
    }

    fn tool_call(call: &str) -> ToolCall {
        ToolCall::new(
            run(),
            TurnId::new("turn-1").expect("turn"),
            CallId::new(call).expect("call"),
            ToolId::new("host_write", M0_REVISION).expect("tool"),
            NormalizedArgs::new("{}").expect("args"),
        )
    }

    fn call_item(call: &str) -> ModelContextItem {
        ModelContextItem::assistant_call("item-call", "ref-call", tool_call(call))
            .expect("call item")
    }

    fn result_item(call: &str, outcome: ToolOutcome) -> ModelContextItem {
        ModelContextItem::tool_result(
            CallId::new(call).expect("call"),
            "item-call",
            "ref-call",
            ToolId::new("host_write", M0_REVISION).expect("tool"),
            outcome,
        )
        .expect("result item")
    }

    fn outcome(status: ExecutionStatus, effect: EffectState, evidence: Evidence) -> ToolOutcome {
        ToolOutcome::new(status, effect, evidence, "observed", false).expect("outcome")
    }

    fn request(target: u64, sequence: u64) -> RewindRequest {
        RewindRequest::new(target, 3, sequence, Settlement::Idle)
    }

    fn stored(records: &[SourceRecord]) -> StoredHistory<'_> {
        StoredHistory::new(3, records)
    }

    #[test]
    fn projects_complete_prefix_and_editable_prompt_separately() {
        let items = vec![
            user("first prompt"),
            assistant("first answer"),
            call_item("call-1"),
            result_item(
                "call-1",
                outcome(
                    ExecutionStatus::Succeeded,
                    EffectState::KnownApplied,
                    Evidence::HostObserved,
                ),
            ),
            ModelContextItem::assistant_text("nxa-derived-memory", "derived summary")
                .expect("projection artifact"),
            user("second prompt"),
            assistant("discarded answer"),
            user("third prompt"),
        ];
        let source = records(items);
        let projection = project_rewind(
            stored(&source),
            &RewindRequest::new(
                6,
                3,
                8,
                Settlement::Settled {
                    run: run(),
                    source_sequence: 8,
                },
            ),
        )
        .expect("safe rewind projects");
        assert_eq!(projection.session, session());
        assert_eq!(projection.logical_revision, 3);
        assert_eq!(projection.retained_through_source_sequence, Some(4));
        assert_eq!(projection.retained_history.len(), 4);
        assert!(projection.retained_history.iter().all(|item| {
            !matches!(
                item,
                ModelContextItem::AssistantText { item_key, .. }
                    if item_key.as_str() == "nxa-derived-memory"
            )
        }));
        assert_eq!(projection.editable_prompt.source_sequence, 6);
        assert_eq!(projection.editable_prompt.text, "second prompt");
        assert!(projection.editable_prompt.images.is_empty());
        assert!(!projection.retained_history.contains(&user("second prompt")));
        assert!(!projection.retained_history.contains(&user("third prompt")));
    }

    #[test]
    fn image_prompt_is_editable_without_entering_retained_history() {
        let image = ImageInput::new(
            "image/png",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aG1sAAAAASUVORK5CYII=",
        )
        .expect("image");
        let source = records(vec![
            user("first"),
            assistant("answer"),
            ModelContextItem::user_image("edit me".into(), image).expect("image prompt"),
            assistant("later"),
        ]);
        let projection = project_rewind(stored(&source), &request(3, 4)).expect("rewind");
        assert_eq!(
            projection.retained_history,
            vec![user("first"), assistant("answer")]
        );
        assert_eq!(projection.editable_prompt.text, "edit me");
        assert_eq!(projection.editable_prompt.images.len(), 1);
        assert_eq!(projection.retained_through_source_sequence, Some(2));
    }

    #[test]
    fn first_prompt_rewinds_to_empty_history() {
        let source = records(vec![user("only"), assistant("answer")]);
        let projection = project_rewind(stored(&source), &request(1, 2)).expect("rewind");
        assert!(projection.retained_history.is_empty());
        assert_eq!(projection.retained_through_source_sequence, None);
        assert_eq!(projection.editable_prompt.text, "only");
    }

    #[test]
    fn rejects_stale_revision_sequence_or_settlement() {
        let source = records(vec![user("first"), user("second")]);
        let mut stale_revision = request(2, 2);
        stale_revision.expected_logical_revision = 2;
        assert_eq!(
            project_rewind(stored(&source), &stale_revision),
            Err(RewindError::StaleRevision)
        );
        assert_eq!(
            project_rewind(stored(&source), &request(2, 1)),
            Err(RewindError::StaleSourceSequence)
        );
        let mut unsettled = request(2, 2);
        unsettled.settlement = Settlement::Unsettled;
        assert_eq!(
            project_rewind(stored(&source), &unsettled),
            Err(RewindError::SettlementUnsettled)
        );
        let mut mismatch = request(2, 2);
        mismatch.settlement = Settlement::Settled {
            run: RunId::new("other-run").expect("run"),
            source_sequence: 2,
        };
        assert_eq!(
            project_rewind(stored(&source), &mismatch),
            Err(RewindError::SettlementMismatch)
        );
    }

    #[test]
    fn rejects_reordered_or_cross_session_records() {
        let source = records(vec![user("first"), user("second"), user("third")]);
        let mut reordered = source.clone();
        reordered.swap(0, 1);
        assert_eq!(
            project_rewind(stored(&reordered), &request(3, 3)),
            Err(RewindError::ReorderedSequence)
        );
        let mut gap = source.clone();
        gap.remove(1);
        assert_eq!(
            project_rewind(stored(&gap), &request(3, 3)),
            Err(RewindError::ReorderedSequence)
        );
        let mut cross = source;
        let other = SessionId::new("session-2").expect("session");
        cross[1] = SourceRecord::new(other, 2, run(), user("second")).expect("record");
        assert_eq!(
            project_rewind(stored(&cross), &request(3, 3)),
            Err(RewindError::WrongSession)
        );
    }

    #[test]
    fn rejects_unpaired_and_cross_exchange_calls() {
        let unpaired = records(vec![user("first"), call_item("call-1")]);
        assert_eq!(
            project_rewind(stored(&unpaired), &request(1, 2)),
            Err(RewindError::UnpairedCall)
        );
        let orphan = records(vec![
            user("first"),
            result_item(
                "call-1",
                outcome(
                    ExecutionStatus::Denied,
                    EffectState::NotStarted,
                    Evidence::HostObserved,
                ),
            ),
        ]);
        assert_eq!(
            project_rewind(stored(&orphan), &request(1, 2)),
            Err(RewindError::UnpairedResult)
        );
        let across = records(vec![
            user("first"),
            call_item("call-1"),
            user("second"),
            result_item(
                "call-1",
                outcome(
                    ExecutionStatus::Succeeded,
                    EffectState::KnownApplied,
                    Evidence::HostObserved,
                ),
            ),
        ]);
        assert_eq!(
            project_rewind(stored(&across), &request(3, 4)),
            Err(RewindError::UnpairedCall)
        );
    }

    #[test]
    fn rejects_non_prompt_cuts_and_uncertain_discarded_effects() {
        let source = records(vec![user("first"), assistant("answer"), user("second")]);
        assert_eq!(
            project_rewind(stored(&source), &request(2, 3)),
            Err(RewindError::NotExchangeBoundary)
        );
        let follow_up = ChildCompletion::new(
            run(),
            RequestId::new("job-1").expect("job"),
            ChildStatus::Completed,
            "background".into(),
            false,
        )
        .expect("child completion")
        .into_follow_up();
        let source = records(vec![ModelContextItem::ChildCompletion(follow_up)]);
        assert_eq!(
            project_rewind(stored(&source), &request(1, 1)),
            Err(RewindError::TargetNotEditable)
        );
        let uncertain = records(vec![
            user("first"),
            assistant("answer"),
            user("second"),
            call_item("call-1"),
            result_item(
                "call-1",
                outcome(
                    ExecutionStatus::Interrupted,
                    EffectState::Unknown,
                    Evidence::Uncertain,
                ),
            ),
        ]);
        assert_eq!(
            project_rewind(stored(&uncertain), &request(3, 5)),
            Err(RewindError::UnsafeDiscardedEffect)
        );
    }

    #[test]
    fn rejects_missing_exchange_start_and_bounds() {
        let source = records(vec![assistant("orphan")]);
        assert_eq!(
            project_rewind(stored(&source), &request(1, 1)),
            Err(RewindError::MissingExchangeStart)
        );
        let empty: Vec<SourceRecord> = Vec::new();
        assert_eq!(
            project_rewind(stored(&empty), &request(1, 0)),
            Err(RewindError::EmptyHistory)
        );
        let mut one = records(vec![user("first")]);
        let record = one.remove(0);
        let too_many = vec![record; MAX_REWIND_RECORDS + 1];
        assert_eq!(
            project_rewind(stored(&too_many), &request(1, 1)),
            Err(RewindError::TooManyRecords)
        );
    }
}
