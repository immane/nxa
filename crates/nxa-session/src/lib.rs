//! Session state and recovery boundary for revision-6 persistent history.
//!
//! macOS, Linux and native Windows x64 MSVC share the revision-6 log,
//! metadata, dependency planner and evidence validation. Platform modules
//! own private file I/O, coordination and publication. Runtime integration is
//! opt-in through an injected store. Old snapshot revisions are unsupported
//! and refused without conversion.

#![forbid(unsafe_code)]

use std::collections::HashSet;
#[cfg(unix)]
use std::fs;
use std::io::Read;
#[cfg(any(unix, test))]
use std::io::Write;
#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Mutex;
#[cfg(unix)]
use std::sync::atomic::AtomicU64;
#[cfg(any(unix, test))]
use std::sync::atomic::Ordering;

use nxa_core::store::StoredMessage;
use nxa_core::{
    AgentError, ApprovedScope, CallId, EffectState, ErrorCategory, Evidence, ExecutionStatus,
    ModelContextItem, NormalizedArgs, RetryGuidance, RunId, SessionCheckpoint, SessionId,
    SessionMetadata, SessionStore, SourceRecord, ToolId, ToolIntentRecord, ToolOutcome,
    ToolOutcomeRecord,
};
use serde_json::{Value, json};

#[cfg(any(
    unix,
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
mod append;
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
pub use append::{WindowsDesktopSelection, WindowsHistoryInspection, WindowsManagedStore};
pub mod diagnostics;
#[cfg(unix)]
pub use append::{AppendOnlySessionStore, ProjectMapping, StoreMode as UnixStoreMode};
mod shared;

pub use shared::SharedHistorySource;

/// Entry point namespace for the shared revision-6 store openers.
pub struct DirectorySessionStore;

/// Maximum encoded snapshot or individual log document size.
pub const MAX_STORE_BYTES: usize = nxa_validation::MAX_DOCUMENT_BYTES;
/// Historical source-count comparison bound used by regression fixtures.
pub const MAX_SOURCE_RECORDS: usize = 16_384;
const SOURCE_PAGE_SIZE: usize = 256;
/// Strict document-parser node bound checked by regression fixtures.
#[cfg(test)]
const MAX_SNAPSHOT_NODES: usize = 200_000;

pub use nxa_config::default_data_dir;

#[cfg(unix)]
static WRITE_NONCE: AtomicU64 = AtomicU64::new(0);

#[cfg(unix)]
fn operations_path_for(snapshot: &Path) -> PathBuf {
    snapshot.with_extension("operations.jsonl")
}

fn session_hex(session: &SessionId) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(session.as_str().len() * 2);
    for byte in session.as_str().bytes() {
        name.push(HEX[usize::from(byte >> 4)] as char);
        name.push(HEX[usize::from(byte & 15)] as char);
    }
    name
}

/// Validated data loaded for an explicit session restore. This is history and
/// metadata only; callers must apply current policy and start a fresh run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredSession {
    checkpoint: SessionCheckpoint,
    source_records: Vec<SourceRecord>,
}

impl RecoveredSession {
    /// Returns the saved checkpoint metadata and active-view messages.
    #[must_use]
    pub fn checkpoint(&self) -> &SessionCheckpoint {
        &self.checkpoint
    }

    /// Returns original records in their validated session sequence.
    #[must_use]
    pub fn source_records(&self) -> &[SourceRecord] {
        &self.source_records
    }

    /// Returns original model-context items without interpreting them as
    /// executable instructions or restoring authorization.
    pub fn items(&self) -> impl Iterator<Item = &ModelContextItem> {
        self.source_records.iter().map(SourceRecord::item)
    }
}

/// Full recovery for bounded snapshots. Unbounded stores should use
/// [`SessionStore::restore_window`] for a selected active history.
pub fn recover_session(
    store: &dyn SessionStore,
    session: &SessionId,
) -> Result<RecoveredSession, AgentError> {
    let checkpoint = store.load_session(session)?;
    if checkpoint.session() != session {
        return Err(store_error(
            "loaded session identity does not match request",
        ));
    }

    let mut source_records = Vec::new();
    let mut after_sequence = 0;
    loop {
        let page = store.load_source_records(session, after_sequence, SOURCE_PAGE_SIZE)?;
        if page.is_empty() {
            break;
        }
        if source_records.len().saturating_add(page.len()) > MAX_SOURCE_RECORDS {
            return Err(store_error("recovered source history exceeds its bound"));
        }
        for record in &page {
            let expected = after_sequence
                .checked_add(1)
                .ok_or_else(|| store_error("source record sequence is exhausted"))?;
            if record.session() != session || record.sequence() != expected {
                return Err(store_error("source history sequence is invalid"));
            }
            after_sequence = record.sequence();
        }
        source_records.extend(page);
    }

    Ok(RecoveredSession {
        checkpoint,
        source_records,
    })
}

fn checkpoint_value(checkpoint: &SessionCheckpoint) -> Value {
    json!({
        "session": checkpoint.session().as_str(),
        "revision": checkpoint.format_revision(),
        "logical_revision": checkpoint.logical_revision(),
        "profile": checkpoint.profile(),
        "messages": checkpoint.messages().iter().map(|message| json!({
            "source": message.source,
            "text": message.text,
            "complete": message.complete,
        })).collect::<Vec<_>>(),
    })
}

fn intent_value(intent: &ToolIntentRecord) -> Value {
    json!({
        "run": intent.run.as_str(),
        "call": intent.call.as_str(),
        "tool": intent.tool.name(),
        "tool_revision": intent.tool.revision(),
        "args": intent.args.as_str(),
        "scope": intent.scope.as_str(),
    })
}

fn outcome_value(outcome: &ToolOutcomeRecord) -> Value {
    json!({
        "run": outcome.run.as_str(),
        "call": outcome.call.as_str(),
        "status": status_name(outcome.status),
        "effect": effect_name(outcome.effect),
        "evidence": evidence_name(outcome.evidence),
        "truncated": outcome.truncated,
    })
}

fn source_record_value(record: &SourceRecord) -> Value {
    json!({
        "session": record.session().as_str(),
        "sequence": record.sequence(),
        "run": record.run().as_str(),
        "item": context_item_value(record.item()),
    })
}

fn context_item_value(item: &ModelContextItem) -> Value {
    match item {
        ModelContextItem::UserText(text) => json!({ "kind": "user_text", "text": text.as_str() }),
        ModelContextItem::UserImage { text, images } => {
            let text = text.as_ref().map_or("", |text| text.as_str());
            if let [image] = images.as_slice() {
                json!({"kind":"user_image", "text":text, "mime":image.mime(), "base64":image.base64()})
            } else {
                let images: Vec<_> = images
                    .iter()
                    .map(|image| json!({"mime": image.mime(), "base64": image.base64()}))
                    .collect();
                json!({"kind":"user_images", "text":text, "images":images})
            }
        }
        ModelContextItem::ChildCompletion(result) => {
            let mut value = json!({
                "kind": "child_completion",
                "parent_run": result.parent().as_str(),
                "job_id": result.job().as_str(),
                "status": result.status().as_str(),
                "text": result.text(),
                "truncated": result.truncated(),
                "follow_up": result.is_follow_up(),
            });
            if let Some(usage) = result.usage() {
                if let Some(input) = usage.input_tokens() {
                    value["usage_input"] = json!(input);
                }
                if let Some(output) = usage.output_tokens() {
                    value["usage_output"] = json!(output);
                }
            }
            value
        }
        ModelContextItem::AssistantText {
            item_key,
            text,
            reasoning,
        } => json!({
            "kind": "assistant_text",
            "item_key": item_key.as_str(),
            "text": text.as_str(),
            "reasoning": reasoning,
        }),
        ModelContextItem::AssistantCall {
            item_key,
            provider_ref,
            call,
            reasoning,
        } => json!({
            "kind": "assistant_call",
            "item_key": item_key.as_str(),
            "provider_ref": provider_ref.as_str(),
            "run": call.run().as_str(),
            "turn": call.turn().as_str(),
            "call": call.call().as_str(),
            "tool": call.tool().name(),
            "tool_revision": call.tool().revision(),
            "args": call.args().as_str(),
            "reasoning": reasoning,
        }),
        ModelContextItem::AssistantDeniedCall {
            call,
            candidate,
            reasoning,
        } => json!({
            "kind": "assistant_denied_call",
            "call": call.as_str(),
            "item_key": candidate.item_key(),
            "provider_ref": candidate.provider_ref(),
            "tool_name": candidate.tool_name(),
            "arguments_json": candidate.arguments_json(),
            "reasoning": reasoning,
        }),
        ModelContextItem::AssistantReasoning { reasoning } => json!({
            "kind": "assistant_reasoning",
            "reasoning": reasoning,
        }),
        ModelContextItem::ToolResult {
            call,
            item_key,
            provider_ref,
            tool,
            outcome,
        } => json!({
            "kind": "tool_result",
            "call": call.as_str(),
            "item_key": item_key.as_str(),
            "provider_ref": provider_ref.as_str(),
            "tool": tool.name(),
            "tool_revision": tool.revision(),
            "status": status_name(outcome.status()),
            "effect": effect_name(outcome.effect()),
            "evidence": evidence_name(outcome.evidence()),
            "content": outcome.content(),
            "truncated": outcome.is_truncated(),
        }),
    }
}

fn parse_source_record(value: &Value) -> Result<SourceRecord, AgentError> {
    check_keys(value, &["session", "sequence", "run", "item"])?;
    SourceRecord::new(
        SessionId::new(string(field(value, "session")?)?)
            .map_err(|_| store_error("session store identity is invalid"))?,
        number(field(value, "sequence")?)?,
        RunId::new(string(field(value, "run")?)?)
            .map_err(|_| store_error("session store identity is invalid"))?,
        parse_context_item(field(value, "item")?)?,
    )
}

fn parse_context_item(value: &Value) -> Result<ModelContextItem, AgentError> {
    let kind = string(field(value, "kind")?)?;
    match kind.as_str() {
        "user_text" => {
            check_keys(value, &["kind", "text"])?;
            ModelContextItem::user_text(string(field(value, "text")?)?)
        }
        "user_image" => {
            check_keys(value, &["kind", "text", "mime", "base64"])?;
            ModelContextItem::user_image(
                string(field(value, "text")?)?,
                nxa_core::provider::ImageInput::new(
                    &string(field(value, "mime")?)?,
                    &string(field(value, "base64")?)?,
                )?,
            )
        }
        "user_images" => {
            use nxa_core::provider::{ImageInput, MAX_PROMPT_IMAGES};
            check_keys(value, &["kind", "text", "images"])?;
            let images = bounded_array(field(value, "images")?, MAX_PROMPT_IMAGES)?
                .iter()
                .map(|image| {
                    check_keys(image, &["mime", "base64"])?;
                    ImageInput::new(
                        &string(field(image, "mime")?)?,
                        &string(field(image, "base64")?)?,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            ModelContextItem::user_images(string(field(value, "text")?)?, images)
        }
        "child_completion" => {
            use nxa_core::provider::{ChildCompletion, ChildStatus};

            let mut keys = vec![
                "kind",
                "parent_run",
                "job_id",
                "status",
                "text",
                "truncated",
            ];
            if value.get("follow_up").is_some() {
                keys.push("follow_up");
            }
            if value.get("usage_input").is_some() {
                keys.push("usage_input");
            }
            if value.get("usage_output").is_some() {
                keys.push("usage_output");
            }
            check_keys(value, &keys)?;
            let item = ChildCompletion::new(
                RunId::new(string(field(value, "parent_run")?)?)
                    .map_err(|_| store_error("child completion parent identity is invalid"))?,
                nxa_core::RequestId::new(string(field(value, "job_id")?)?)
                    .map_err(|_| store_error("child completion job identity is invalid"))?,
                ChildStatus::parse(&string(field(value, "status")?)?)?,
                string(field(value, "text")?)?,
                boolean(field(value, "truncated")?)?,
            )?;
            let item = if value
                .get("follow_up")
                .map(boolean)
                .transpose()?
                .unwrap_or(false)
            {
                item.into_follow_up()
            } else {
                item
            };
            let input = value.get("usage_input").map(number).transpose()?;
            let output = value.get("usage_output").map(number).transpose()?;
            let item = if input.is_some() || output.is_some() {
                item.with_usage(nxa_core::Usage::new(
                    input,
                    output,
                    nxa_core::UsageFinality::Final,
                ))
            } else {
                item
            };
            Ok(ModelContextItem::ChildCompletion(item))
        }
        "assistant_text" => {
            check_keys(value, &["kind", "item_key", "text", "reasoning"])?;
            ModelContextItem::assistant_text_with_reasoning(
                string(field(value, "item_key")?)?,
                string(field(value, "text")?)?,
                optional_string(field(value, "reasoning")?)?,
            )
        }
        "assistant_call" => {
            check_keys(
                value,
                &[
                    "kind",
                    "item_key",
                    "provider_ref",
                    "run",
                    "turn",
                    "call",
                    "tool",
                    "tool_revision",
                    "args",
                    "reasoning",
                ],
            )?;
            let tool = ToolId::new(
                string(field(value, "tool")?)?,
                u32::try_from(number(field(value, "tool_revision")?)?)
                    .map_err(|_| store_error("session store tool identity is invalid"))?,
            )
            .map_err(|_| store_error("session store tool identity is invalid"))?;
            let admitted = nxa_core::ToolCall::new(
                RunId::new(string(field(value, "run")?)?)
                    .map_err(|_| store_error("session store identity is invalid"))?,
                nxa_core::TurnId::new(string(field(value, "turn")?)?)
                    .map_err(|_| store_error("session store identity is invalid"))?,
                CallId::new(string(field(value, "call")?)?)
                    .map_err(|_| store_error("session store identity is invalid"))?,
                tool,
                NormalizedArgs::new(string(field(value, "args")?)?)?,
            );
            ModelContextItem::assistant_call_with_reasoning(
                string(field(value, "item_key")?)?,
                string(field(value, "provider_ref")?)?,
                admitted,
                optional_string(field(value, "reasoning")?)?,
            )
        }
        "assistant_denied_call" => {
            check_keys(
                value,
                &[
                    "kind",
                    "call",
                    "item_key",
                    "provider_ref",
                    "tool_name",
                    "arguments_json",
                    "reasoning",
                ],
            )?;
            let candidate = nxa_core::CallCandidate::new(
                string(field(value, "item_key")?)?,
                string(field(value, "provider_ref")?)?,
                string(field(value, "tool_name")?)?,
                string(field(value, "arguments_json")?)?,
            )?;
            ModelContextItem::assistant_denied_call(
                CallId::new(string(field(value, "call")?)?)
                    .map_err(|_| store_error("session store identity is invalid"))?,
                candidate,
                optional_string(field(value, "reasoning")?)?,
            )
        }
        "assistant_reasoning" => {
            check_keys(value, &["kind", "reasoning"])?;
            ModelContextItem::assistant_reasoning(string(field(value, "reasoning")?)?)
        }
        "tool_result" => {
            check_keys(
                value,
                &[
                    "kind",
                    "call",
                    "item_key",
                    "provider_ref",
                    "tool",
                    "tool_revision",
                    "status",
                    "effect",
                    "evidence",
                    "content",
                    "truncated",
                ],
            )?;
            let status = parse_status(string(field(value, "status")?)?)?;
            let effect = parse_effect(string(field(value, "effect")?)?)?;
            check_outcome(status, effect)?;
            let outcome = ToolOutcome::new(
                status,
                effect,
                parse_evidence(string(field(value, "evidence")?)?)?,
                string(field(value, "content")?)?,
                boolean(field(value, "truncated")?)?,
            )?;
            ModelContextItem::tool_result(
                CallId::new(string(field(value, "call")?)?)
                    .map_err(|_| store_error("session store identity is invalid"))?,
                string(field(value, "item_key")?)?,
                string(field(value, "provider_ref")?)?,
                ToolId::new(
                    string(field(value, "tool")?)?,
                    u32::try_from(number(field(value, "tool_revision")?)?)
                        .map_err(|_| store_error("session store tool identity is invalid"))?,
                )
                .map_err(|_| store_error("session store tool identity is invalid"))?,
                outcome,
            )
        }
        _ => Err(store_error("session store context item kind is invalid")),
    }
}

fn optional_string(value: &Value) -> Result<Option<String>, AgentError> {
    match value {
        Value::Null => Ok(None),
        Value::String(value) => Ok(Some(value.clone())),
        _ => Err(store_error("session store is invalid")),
    }
}

fn parse_checkpoint(value: &Value) -> Result<SessionCheckpoint, AgentError> {
    check_keys(
        value,
        &[
            "session",
            "revision",
            "logical_revision",
            "profile",
            "messages",
        ],
    )?;
    let session = SessionId::new(string(field(value, "session")?)?)
        .map_err(|_| store_error("session store identity is invalid"))?;
    let revision = u32::try_from(number(field(value, "revision")?)?)
        .map_err(|_| store_error("session store revision is invalid"))?;
    let logical_revision = number(field(value, "logical_revision")?)?;
    let profile = string(field(value, "profile")?)?;
    let messages = bounded_array(
        field(value, "messages")?,
        nxa_core::store::MAX_STORED_MESSAGES,
    )?
    .iter()
    .map(|message| {
        check_keys(message, &["source", "text", "complete"])?;
        Ok(StoredMessage {
            source: string(field(message, "source")?)?,
            text: string(field(message, "text")?)?,
            complete: boolean(field(message, "complete")?)?,
        })
    })
    .collect::<Result<Vec<_>, AgentError>>()?;
    SessionCheckpoint::new(session, revision, logical_revision, messages, profile)
}

fn parse_intent(value: &Value) -> Result<ToolIntentRecord, AgentError> {
    check_keys(
        value,
        &["run", "call", "tool", "tool_revision", "args", "scope"],
    )?;
    let run = RunId::new(string(field(value, "run")?)?)
        .map_err(|_| store_error("session store identity is invalid"))?;
    let call = CallId::new(string(field(value, "call")?)?)
        .map_err(|_| store_error("session store identity is invalid"))?;
    let tool_revision = u32::try_from(number(field(value, "tool_revision")?)?)
        .map_err(|_| store_error("session store tool identity is invalid"))?;
    let tool = ToolId::new(string(field(value, "tool")?)?, tool_revision)
        .map_err(|_| store_error("session store tool identity is invalid"))?;
    let args = NormalizedArgs::new(string(field(value, "args")?)?)?;
    let scope = ApprovedScope::new(string(field(value, "scope")?)?)?;
    Ok(ToolIntentRecord {
        run,
        call,
        tool,
        args,
        scope,
    })
}

fn parse_outcome(value: &Value) -> Result<ToolOutcomeRecord, AgentError> {
    check_keys(
        value,
        &["run", "call", "status", "effect", "evidence", "truncated"],
    )?;
    let status = parse_status(string(field(value, "status")?)?)?;
    let effect = parse_effect(string(field(value, "effect")?)?)?;
    check_outcome(status, effect)?;
    Ok(ToolOutcomeRecord {
        run: RunId::new(string(field(value, "run")?)?)
            .map_err(|_| store_error("session store identity is invalid"))?,
        call: CallId::new(string(field(value, "call")?)?)
            .map_err(|_| store_error("session store identity is invalid"))?,
        status,
        effect,
        evidence: parse_evidence(string(field(value, "evidence")?)?)?,
        truncated: boolean(field(value, "truncated")?)?,
    })
}

fn check_outcome(status: ExecutionStatus, effect: EffectState) -> Result<(), AgentError> {
    if status == ExecutionStatus::Denied && effect != EffectState::NotStarted {
        return Err(store_error("session store outcome is inconsistent"));
    }
    Ok(())
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value, AgentError> {
    value
        .as_object()
        .and_then(|map| map.get(key))
        .ok_or_else(|| store_error("session store is invalid"))
}

fn check_keys(value: &Value, expected: &[&str]) -> Result<(), AgentError> {
    let object = value
        .as_object()
        .ok_or_else(|| store_error("session store is invalid"))?;
    if object.len() != expected.len() || object.keys().any(|key| !expected.contains(&key.as_str()))
    {
        return Err(store_error("session store fields are invalid"));
    }
    Ok(())
}

fn string(value: &Value) -> Result<String, AgentError> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| store_error("session store is invalid"))
}

fn number(value: &Value) -> Result<u64, AgentError> {
    value
        .as_u64()
        .ok_or_else(|| store_error("session store is invalid"))
}

fn boolean(value: &Value) -> Result<bool, AgentError> {
    value
        .as_bool()
        .ok_or_else(|| store_error("session store is invalid"))
}

fn bounded_array(value: &Value, limit: usize) -> Result<&Vec<Value>, AgentError> {
    let items = value
        .as_array()
        .ok_or_else(|| store_error("session store is invalid"))?;
    if items.len() > limit {
        return Err(store_error("session store record limit is exceeded"));
    }
    Ok(items)
}

fn status_name(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Succeeded => "succeeded",
        ExecutionStatus::Failed => "failed",
        ExecutionStatus::Denied => "denied",
        ExecutionStatus::Cancelled => "cancelled",
        ExecutionStatus::TimedOut => "timed_out",
        ExecutionStatus::Interrupted => "interrupted",
    }
}

fn parse_status(value: String) -> Result<ExecutionStatus, AgentError> {
    match value.as_str() {
        "succeeded" => Ok(ExecutionStatus::Succeeded),
        "failed" => Ok(ExecutionStatus::Failed),
        "denied" => Ok(ExecutionStatus::Denied),
        "cancelled" => Ok(ExecutionStatus::Cancelled),
        "timed_out" => Ok(ExecutionStatus::TimedOut),
        "interrupted" => Ok(ExecutionStatus::Interrupted),
        _ => Err(store_error("session store outcome is invalid")),
    }
}

fn effect_name(effect: EffectState) -> &'static str {
    match effect {
        EffectState::NotStarted => "not_started",
        EffectState::KnownNotApplied => "known_not_applied",
        EffectState::KnownApplied => "known_applied",
        EffectState::Unknown => "unknown",
    }
}

fn parse_effect(value: String) -> Result<EffectState, AgentError> {
    match value.as_str() {
        "not_started" => Ok(EffectState::NotStarted),
        "known_not_applied" => Ok(EffectState::KnownNotApplied),
        "known_applied" => Ok(EffectState::KnownApplied),
        "unknown" => Ok(EffectState::Unknown),
        _ => Err(store_error("session store outcome is invalid")),
    }
}

fn evidence_name(evidence: Evidence) -> &'static str {
    match evidence {
        Evidence::HostObserved => "host_observed",
        Evidence::PluginReported => "plugin_reported",
        Evidence::Uncertain => "uncertain",
    }
}

fn parse_evidence(value: String) -> Result<Evidence, AgentError> {
    match value.as_str() {
        "host_observed" => Ok(Evidence::HostObserved),
        "plugin_reported" => Ok(Evidence::PluginReported),
        "uncertain" => Ok(Evidence::Uncertain),
        _ => Err(store_error("session store outcome is invalid")),
    }
}

#[cfg(unix)]
fn atomic_write(
    path: &Path,
    bytes: &[u8],
    write_uncertain: &mut bool,
    sync: impl FnOnce(&Path) -> Result<(), AgentError>,
) -> Result<(), AgentError> {
    let parent = path
        .parent()
        .ok_or_else(|| store_error("session store path is invalid"))?;
    let nonce = WRITE_NONCE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temporary = parent.join(format!(
        ".session-store-{}-{nanos}-{nonce}.tmp",
        std::process::id()
    ));
    let mut file = create_private(&temporary)
        .map_err(|_| store_error("session store could not be written"))?;
    if file.write_all(bytes).is_err() || file.sync_all().is_err() {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(store_error("session store could not be written"));
    }
    drop(file);
    if fs::rename(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(store_error("session store could not be written"));
    }
    // Publication has occurred. Do not use the old in-memory snapshot if
    // confirming durability fails; reopening must reconcile it with disk.
    *write_uncertain = true;
    sync(parent)?;
    *write_uncertain = false;
    Ok(())
}

#[cfg(unix)]
#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(unix)]
#[cfg(unix)]
fn open_operations(path: &Path, write: bool, append: bool) -> Result<Option<File>, AgentError> {
    use rustix::fs::{Mode, OFlags, open};
    let mut flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    flags |= if write { OFlags::RDWR } else { OFlags::RDONLY };
    if append {
        flags |= OFlags::APPEND | OFlags::CREATE;
    }
    match open(path, flags, Mode::from_raw_mode(0o600)) {
        Ok(fd) => Ok(Some(File::from(fd))),
        Err(rustix::io::Errno::NOENT) if !append => Ok(None),
        Err(_) => Err(store_error("session operation journal could not be opened")),
    }
}

#[cfg(unix)]
#[cfg(unix)]
fn prepare_directory(path: &Path) -> Result<(), AgentError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    match builder.create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(store_error("session store directory could not be created")),
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| store_error("session store directory is invalid"))?;
    if !metadata.file_type().is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(store_error("session store directory is not private"));
    }
    Ok(())
}

#[cfg(unix)]
#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), AgentError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| store_error("session store durability could not be confirmed"))
}

fn store_error(message: &'static str) -> AgentError {
    AgentError::new(
        ErrorCategory::StorageFailure,
        message,
        RetryGuidance::DoNotRetry,
    )
    .expect("static session-store message builds")
}

pub(crate) fn session_unavailable_error() -> AgentError {
    AgentError::new(
        ErrorCategory::InvalidInput,
        "saved session is not available in this project",
        RetryGuidance::DoNotRetry,
    )
    .expect("static session availability message builds")
}

fn capacity_error(message: &'static str) -> AgentError {
    AgentError::new(
        ErrorCategory::ResourceLimit,
        message,
        RetryGuidance::DoNotRetry,
    )
    .expect("static session-store capacity message builds")
}

#[cfg(test)]
mod codec_tests {
    use super::*;

    #[test]
    fn image_source_round_trips_as_typed_input() {
        use nxa_core::provider::ImageInput;
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aG1sAAAAASUVORK5CYII=";
        let item = ModelContextItem::user_image(
            "Describe the image".to_owned(),
            ImageInput::new("image/png", png).unwrap(),
        )
        .unwrap();
        let encoded = context_item_value(&item);
        assert_eq!(parse_context_item(&encoded).unwrap(), item);
        assert!(!format!("{item:?}").contains(png));
        let mut invalid = encoded;
        invalid["mime"] = json!("image/jpeg");
        assert!(parse_context_item(&invalid).is_err());
    }

    #[test]
    fn multiple_image_source_preserves_order_without_requiring_prompt_text() {
        use nxa_core::provider::ImageInput;
        let png = ImageInput::new("image/png", "iVBORw0KGgo=").unwrap();
        let jpeg = ImageInput::new("image/jpeg", "/9j/AAAA/9k=").unwrap();
        let item = ModelContextItem::user_images(String::new(), vec![png, jpeg]).unwrap();
        let encoded = context_item_value(&item);
        assert_eq!(encoded["kind"], "user_images");
        assert_eq!(encoded["images"][0]["mime"], "image/png");
        assert_eq!(encoded["images"][1]["mime"], "image/jpeg");
        assert_eq!(parse_context_item(&encoded).unwrap(), item);
    }

    #[test]
    fn child_completion_source_round_trips_and_rejects_invalid_provenance() {
        use nxa_core::provider::{ChildCompletion, ChildStatus};

        let item = ModelContextItem::ChildCompletion(
            ChildCompletion::new(
                RunId::new("original-parent").unwrap(),
                nxa_core::RequestId::new("job-one").unwrap(),
                ChildStatus::Completed,
                "untrusted evidence".into(),
                true,
            )
            .unwrap()
            .with_usage(nxa_core::Usage::new(
                Some(7),
                Some(3),
                nxa_core::UsageFinality::Final,
            )),
        );
        let mut value = context_item_value(&item);
        assert_eq!(value["kind"], "child_completion");
        assert_eq!(value["usage_input"], 7);
        assert_eq!(value["usage_output"], 3);
        assert_eq!(parse_context_item(&value).unwrap(), item);
        value["job_id"] = json!("invalid identity!");
        assert!(parse_context_item(&value).is_err());
        value["job_id"] = json!("job-one");
        value["status"] = json!("cancelled");
        assert!(
            parse_context_item(&value).is_err(),
            "cancelled results cannot have answer text"
        );
    }

    #[test]
    fn snapshot_node_limit_matches_strict_document_parser() {
        let mut value = String::from("{\"nodes\":[");
        value.push_str(&vec!["0"; MAX_SNAPSHOT_NODES - 2].join(","));
        value.push_str("]}");
        assert!(nxa_validation::parse_document_object(&value, MAX_STORE_BYTES).is_ok());
        value.insert_str(value.len() - 2, ",0");
        assert!(nxa_validation::parse_document_object(&value, MAX_STORE_BYTES).is_err());
    }
}
