//! Revision-6 logs and metadata. Old snapshot layouts are refused without conversion.

use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};

#[cfg(all(test, unix))]
mod fixtures;
#[cfg(unix)]
#[path = "append/unix.rs"]
mod host;
#[cfg(windows)]
#[path = "append/windows.rs"]
mod host;
mod index;
mod log;
#[cfg(unix)]
mod unified;
#[cfg(windows)]
use WindowsHistoryInspection as AppendOnlySessionStore;
#[cfg(windows)]
pub use host::{WindowsDesktopSelection, WindowsHistoryInspection, WindowsManagedStore};
#[cfg(unix)]
use host::{check_directory, existing};
use host::{private, reader, same_file};
use index::Entry;
use log::Log;
#[cfg(unix)]
use log::encode_event;
use nxa_core::store::{SessionCursor, SessionPage};
#[cfg(unix)]
pub use unified::ProjectMapping;

const REVISION: u64 = 6;
const EVENTS: &str = "events.jsonl";
#[cfg(any(unix, windows))]
const WARNING_BYTES: u64 = 256 * 1024 * 1024;

fn pre_dispatch(outcome: &ToolOutcomeRecord) -> bool {
    matches!(
        outcome.status,
        ExecutionStatus::Denied | ExecutionStatus::Failed
    ) && outcome.effect == EffectState::NotStarted
        && outcome.evidence == Evidence::HostObserved
}

fn invalid() -> AgentError {
    store_error("invalid session log or index")
}
fn io_error(_: std::io::Error) -> AgentError {
    store_error("session storage I/O failed; reopen to reconcile")
}
fn document(bytes: &[u8]) -> Result<Value, AgentError> {
    if bytes.len() > MAX_STORE_BYTES {
        return Err(capacity_error("session record exceeds the document limit"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    nxa_validation::parse_document_object(text, MAX_STORE_BYTES).map_err(|_| invalid())
}

#[cfg(unix)]
struct Writer {
    log: Log,
    bindings: Mutex<host::Stamp>,
    _lease: host::Lease,
}

/// Access intent for opening an append-only session store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(unix)]
pub enum StoreMode {
    /// Normal session use may create the store, index and lock files.
    Normal,
    /// Read-only inspection and previews never create or modify storage.
    Inspect,
    /// An existing store opened for explicit maintenance. Previews remain
    /// read-only and only an explicit rewrite may create locks or write data.
    Maintenance,
}

fn busy_lease_error() -> AgentError {
    AgentError::new(
        ErrorCategory::StorageFailure,
        "session is in use by another writer",
        RetryGuidance::RetryAfterBackoff,
    )
    .expect("static message")
}

/// A shared directory with independent writer lifetimes per open session.
/// Drop the handle or explicitly close an idle session to release its lease.
#[cfg(unix)]
pub struct AppendOnlySessionStore {
    root: host::Root,
    project: Option<String>,
    mode: StoreMode,
    binding: host::Binding,
    writers: HashMap<SessionId, Writer>,
    provisional: HashSet<SessionId>,
    read_cache: Mutex<Option<Log>>,
}

impl AppendOnlySessionStore {
    #[cfg(unix)]
    fn from_binding(
        root: host::Root,
        mode: StoreMode,
        project: Option<String>,
        binding: host::Binding,
    ) -> Self {
        Self {
            root,
            project,
            mode,
            binding,
            writers: HashMap::new(),
            provisional: HashSet::new(),
            read_cache: Mutex::new(None),
        }
    }

    #[cfg(unix)]
    fn cursor_scope(&self) -> Option<&str> {
        self.project.as_deref()
    }

    #[cfg(unix)]
    fn accepts(&self, entry: &Entry) -> bool {
        self.project.as_ref().is_none_or(|id| id == &entry.project)
    }

    fn lookup(&self, id: &SessionId) -> Result<Option<Entry>, AgentError> {
        let entry = self.index()?.find(id, false)?;
        if entry.as_ref().is_some_and(|e| !self.accepts(e)) {
            return Err(session_unavailable_error());
        }
        Ok(entry)
    }
}

#[cfg(unix)]
impl AppendOnlySessionStore {
    pub fn for_project(&self, project: &str) -> Result<Self, AgentError> {
        let project = index::project_id(project.into())?;
        if self.project.as_ref().is_some_and(|p| p != &project) {
            return Err(session_unavailable_error());
        }
        Ok(Self::from_binding(
            self.root.clone(),
            self.mode,
            Some(project),
            self.binding.clone(),
        ))
    }

    fn check_writer(&self, writer: &Writer) -> Result<(), AgentError> {
        self.check_scope()?;
        let log = &writer.log;
        // Publication replaces the project map. Do not scan it on each
        // append, but invalidate the owner's scope on any change.
        let mut stamp = writer.bindings.lock().map_err(|_| invalid())?;
        let current = self.binding_stamp()?;
        if !same_file(&stamp, &current) {
            if self.lookup(&log.entry.id)?.as_ref() != Some(&log.entry) {
                return Err(session_unavailable_error());
            }
            *stamp = current;
        }
        if log.uncertain {
            return Err(store_error("session requires recovery; reopen the store"));
        }
        if !log.matches(&self.event_stamp(&log.entry.id)?) {
            return Err(invalid());
        }
        Ok(())
    }

    fn read<T>(
        &self,
        id: &SessionId,
        f: impl FnOnce(&Log) -> Result<T, AgentError>,
    ) -> Result<T, AgentError> {
        if let Some(writer) = self.writers.get(id) {
            self.check_writer(writer)?;
            return f(&writer.log);
        }
        let _lease = self.lease(id, false)?;
        let cache = self.cached_log(id)?;
        f(cache.as_ref().ok_or_else(invalid)?)
    }

    // The caller holds the shared session lease through the last read.
    fn cached_log(
        &self,
        id: &SessionId,
    ) -> Result<std::sync::MutexGuard<'_, Option<Log>>, AgentError> {
        let entry = self.lookup(id)?.ok_or_else(session_unavailable_error)?;
        let file = self.body(id, false)?;
        let meta = private(&file)?;
        let mut cache = self.read_cache.lock().map_err(|_| invalid())?;
        if let Some(log) = cache.as_ref()
            && log.entry == entry
            && log.matches(&meta)
        {
            return Ok(cache);
        }
        *cache = Some(Log::fold(file, entry)?);
        Ok(cache)
    }

    fn acquire(
        &mut self,
        id: &SessionId,
        create: Option<&SessionCheckpoint>,
    ) -> Result<bool, AgentError> {
        if self.mode != StoreMode::Normal {
            return Err(store_error("session store is not writable for session use"));
        }
        if let Some(writer) = self.writers.get(id) {
            self.check_writer(writer)?;
            return Ok(false);
        }
        let lease = self.lease(id, true)?;
        let found = self.lookup(id)?;
        let created = found.is_none();
        let entry = if let Some(entry) = found {
            entry
        } else {
            let cp = create.ok_or_else(session_unavailable_error)?;
            self.prepare_session(id)?;
            self.publish(id, None, Some(cp), None)?
                .ok_or_else(invalid)?
        };
        let log = Log::open_writer(self.body(id, true)?, entry)?;
        let bindings = Mutex::new(self.binding_stamp()?);
        self.writers.insert(
            id.clone(),
            Writer {
                log,
                bindings,
                _lease: lease,
            },
        );
        Ok(created)
    }

    fn writer(&mut self, id: &SessionId) -> Result<&mut Log, AgentError> {
        self.acquire(id, None)?;
        Ok(&mut self.writers.get_mut(id).ok_or_else(invalid)?.log)
    }

    fn append_sources(
        &mut self,
        id: &SessionId,
        encode: impl FnOnce(&Log) -> Result<Vec<u8>, AgentError>,
    ) -> Result<u64, AgentError> {
        let log = self.writer(id)?;
        let bytes = encode(log)?;
        let Some(title) = log.new_title(&bytes)? else {
            log.append(&bytes)?;
            return Ok(log.last);
        };
        // Publish the first prompt and its index label in one recoverable transaction.
        let old = log.entry.clone();
        let mut after = old.clone();
        after.title = Some(title);
        let mut writer = self.writers.remove(id).ok_or_else(invalid)?;
        let result = self.publish_change(
            id,
            Some(&old),
            Some(after),
            Some(&bytes),
            Some(&mut writer.log),
            None,
        );
        writer.log.uncertain = result.is_err();
        let last = writer.log.last;
        self.writers.insert(id.clone(), writer);
        result.map(|_| last)
    }

    /// Called by the owner only after the last storage worker has finished.
    pub fn close_session(&mut self, id: &SessionId) {
        self.provisional.remove(id);
        self.writers.remove(id);
    }

    pub fn metadata(&self, id: &SessionId) -> Result<Option<SessionMetadata>, AgentError> {
        Ok(self.lookup(id)?.map(|e| SessionMetadata {
            session: e.id,
            logical_revision: e.revision,
        }))
    }
}

#[cfg(unix)]
impl SessionStore for AppendOnlySessionStore {
    fn create_branch(
        &mut self,
        cp: &SessionCheckpoint,
        records: &[SourceRecord],
    ) -> Result<(), AgentError> {
        let id = cp.session();
        if self.mode != StoreMode::Normal
            || !cp.messages().is_empty()
            || records.len() > MAX_SOURCE_RECORDS
            || self.writers.contains_key(id)
        {
            return Err(invalid());
        }
        let mut bytes = encode_event("checkpoint", checkpoint_value(cp))?;
        for (index, record) in records.iter().enumerate() {
            if record.session() != id
                || record.sequence() != index as u64 + 1
                || matches!(record.item(), ModelContextItem::AssistantCall { call, .. } if call.run() != record.run())
            {
                return Err(invalid());
            }
            let encoded = encode_event(
                "source_batch",
                Value::Array(vec![source_record_value(record)]),
            )?;
            if bytes.len().saturating_add(encoded.len()) > MAX_STORE_BYTES {
                return Err(store_error("history branch exceeds its byte bound"));
            }
            bytes.extend_from_slice(&encoded);
        }
        let _lease = self.lease(id, true)?;
        if self.lookup(id)?.is_some() {
            return Err(store_error("history branch already exists"));
        }
        let entry = Entry {
            id: id.clone(),
            generation: 0,
            revision: cp.logical_revision(),
            title: records.iter().find_map(SourceRecord::prompt_title),
            project: self.project.clone().ok_or_else(session_unavailable_error)?,
        };
        self.prepare_session(id)?;
        self.publish_change(id, None, Some(entry), Some(&bytes), None, None)?;
        Ok(())
    }

    fn indexed(&self) -> bool {
        true
    }
    fn project_store(
        &self,
        project: Option<&str>,
    ) -> Result<Option<Box<dyn SessionStore + Send>>, AgentError> {
        let project = project
            .or(self.project.as_deref())
            .ok_or_else(session_unavailable_error)?;
        Ok(Some(Box::new(self.for_project(project)?)))
    }
    fn saved_identity(&self, id: &SessionId) -> Result<Option<(String, u64, u64)>, AgentError> {
        Ok(self
            .lookup(id)?
            .map(|e| (e.project, e.revision, e.generation)))
    }
    fn list_page(
        &self,
        cursor: Option<&SessionCursor>,
        limit: usize,
    ) -> Result<SessionPage, AgentError> {
        self.read_page(cursor, limit)
    }

    fn take_size_warning(&mut self, id: &SessionId) -> bool {
        self.writers
            .get_mut(id)
            .is_some_and(|w| std::mem::take(&mut w.log.warning))
    }

    fn list_sessions(&self, limit: usize) -> Result<Vec<SessionMetadata>, AgentError> {
        let mut items = Vec::new();
        let mut cursor = None;
        while items.len() < limit {
            let page = self.list_page(cursor.as_ref(), limit - items.len())?;
            items.extend(page.sessions);
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        Ok(items)
    }

    fn load_session(&self, id: &SessionId) -> Result<SessionCheckpoint, AgentError> {
        self.read(id, |log| Ok(log.checkpoint.clone()))
    }

    fn initialize_session(&mut self, cp: &SessionCheckpoint) -> Result<bool, AgentError> {
        let id = cp.session();
        let held = self.writers.contains_key(id);
        let created = self.acquire(id, Some(cp))?;
        // Keep an empty session leased across the runtime's first-input
        // check and append. Nonempty history requires an explicit restore.
        if !held
            && !created
            && self.writers.get(id).is_some_and(|writer| {
                writer.log.last != 0 || !writer.log.checkpoint.messages().is_empty()
            })
        {
            self.close_session(id);
        }
        Ok(created)
    }

    fn prepare_restore(&mut self, id: &SessionId) -> Result<(), AgentError> {
        if !self.writers.contains_key(id) {
            self.acquire(id, None)?;
            self.provisional.insert(id.clone());
        }
        Ok(())
    }

    fn finish_restore(&mut self, id: &SessionId, accepted: bool) {
        if self.provisional.remove(id) && !accepted {
            self.close_session(id)
        }
    }

    fn save_checkpoint(&mut self, cp: &SessionCheckpoint) -> Result<(), AgentError> {
        let id = cp.session();
        if self.acquire(id, Some(cp))? {
            return Ok(());
        }
        let mut writer = self.writers.remove(id).ok_or_else(invalid)?;
        let result = if writer.log.checkpoint == *cp {
            Ok(())
        } else if cp.logical_revision() <= writer.log.entry.revision {
            Err(store_error("stale or conflicting session checkpoint"))
        } else {
            let old = writer.log.entry.clone();
            match self.publish(id, Some(&old), Some(cp), Some(&mut writer.log)) {
                Ok(Some(entry)) => {
                    writer.log.entry = entry;
                    Ok(())
                }
                Ok(None) => Err(invalid()),
                Err(e) => {
                    writer.log.uncertain = true;
                    Err(e)
                }
            }
        };
        self.writers.insert(id.clone(), writer);
        result
    }

    fn delete_session(&mut self, id: &SessionId) -> Result<(), AgentError> {
        if self.mode == StoreMode::Inspect {
            return Err(store_error("session store is read-only"));
        }
        let _lease = if let Some(writer) = self.writers.get(id) {
            self.check_writer(writer)?;
            None
        } else {
            Some(self.lease(id, true)?)
        };
        let entry = self.lookup(id)?.ok_or_else(session_unavailable_error)?;
        Log::fold(self.body(id, false)?, entry.clone())?;
        self.publish(id, Some(&entry), None, None)?;
        self.close_session(id);
        Ok(())
    }

    fn record_intent(&mut self, _: &ToolIntentRecord) -> Result<(), AgentError> {
        Err(store_error(
            "session identity is required for operation records",
        ))
    }

    fn record_outcome(&mut self, _: &ToolOutcomeRecord) -> Result<(), AgentError> {
        Err(store_error(
            "session identity is required for operation records",
        ))
    }

    fn record_session_intent(
        &mut self,
        id: &SessionId,
        intent: &ToolIntentRecord,
    ) -> Result<(), AgentError> {
        self.writer(id)?
            .append(&encode_event("intent", intent_value(intent))?)
    }

    fn record_session_outcome(
        &mut self,
        id: &SessionId,
        outcome: &ToolOutcomeRecord,
    ) -> Result<(), AgentError> {
        self.writer(id)?
            .append(&encode_event("outcome", outcome_value(outcome))?)
    }

    fn append_source_record(&mut self, record: &SourceRecord) -> Result<(), AgentError> {
        self.append_sources(record.session(), |_| {
            encode_event(
                "source_batch",
                Value::Array(vec![source_record_value(record)]),
            )
        })
        .map(|_| ())
    }

    fn append_source_items(
        &mut self,
        id: &SessionId,
        run: &RunId,
        items: &[ModelContextItem],
    ) -> Result<u64, AgentError> {
        if items.is_empty() {
            return Ok(self.writer(id)?.last);
        }
        self.append_sources(id, |log| log.encode_items(run, items))
    }

    fn last_source_sequence(&self, id: &SessionId) -> Result<u64, AgentError> {
        self.read(id, |log| Ok(log.last))
    }

    fn load_source_records(
        &self,
        id: &SessionId,
        after: u64,
        limit: usize,
    ) -> Result<Vec<SourceRecord>, AgentError> {
        self.read(id, |log| log.page(after, limit))
    }

    fn restore_window(
        &self,
        id: &SessionId,
        max_items: usize,
        max_bytes: usize,
    ) -> Result<Option<(Vec<SourceRecord>, usize)>, AgentError> {
        self.read(id, |log| log.window(max_items, max_bytes).map(Some))
    }
}

#[cfg(all(test, unix))]
mod tests;
