//! Opt-in Unix directory format. No implicit conversion of snapshot stores.

use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;

mod index;
mod log;
use index::Entry;
use log::{Log, encode_event};
use nxa_core::store::{SessionCursor, SessionPage};

const REVISION: u64 = 6;
const EVENTS: &str = "events.jsonl";
const WARNING_BYTES: u64 = 256 * 1024 * 1024;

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

fn private(file: &File) -> Result<fs::Metadata, AgentError> {
    let meta = file.metadata().map_err(io_error)?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(invalid());
    }
    Ok(meta)
}

fn check_directory(path: &Path) -> Result<(), AgentError> {
    let meta = fs::symlink_metadata(path).map_err(io_error)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 {
        return Err(invalid());
    }
    Ok(())
}

fn existing(path: &Path, write: bool) -> Result<File, AgentError> {
    let file = open_operations(path, write, false)?.ok_or_else(invalid)?;
    private(&file)?;
    Ok(file)
}

fn lock_file(path: &Path) -> Result<File, AgentError> {
    let file = open_operations(path, true, true)?.ok_or_else(invalid)?;
    private(&file)?;
    Ok(file)
}

struct Writer {
    log: Log,
    _lease: File,
}

/// A shared directory with independent writer lifetimes per open session.
/// Drop the handle or explicitly close an idle session to release its lease.
pub struct AppendOnlySessionStore {
    root: PathBuf,
    _legacy_guard: File,
    writers: HashMap<SessionId, Writer>,
    provisional: HashSet<SessionId>,
    read_cache: Mutex<Option<Log>>,
}

impl DirectorySessionStore {
    /// Opens a new or existing revision-6 store, never a v5 snapshot root.
    pub fn open_append_only(
        directory: impl Into<PathBuf>,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        let root = directory.into();
        prepare_directory(&root)?;
        let guard = lock_file(&root.join("session-store.lock"))?;
        guard
            .try_lock_shared()
            .map_err(|_| store_error("legacy session store is in use"))?;
        let store = AppendOnlySessionStore {
            root,
            _legacy_guard: guard,
            writers: HashMap::new(),
            provisional: HashSet::new(),
            read_cache: Mutex::new(None),
        };
        store.initialize()?;
        Ok(store)
    }
}

impl AppendOnlySessionStore {
    fn directory(&self, id: &SessionId) -> PathBuf {
        self.root.join("sessions").join(session_hex(id))
    }

    fn index_lock(&self) -> Result<File, AgentError> {
        let file = lock_file(&self.root.join("index.lock"))?;
        file.lock().map_err(io_error)?;
        Ok(file)
    }

    fn lease(&self, id: &SessionId, write: bool) -> Result<File, AgentError> {
        let path = self.root.join("locks");
        check_directory(&path)?;
        let file = lock_file(&path.join(format!("{}.lock", session_hex(id))))?;
        let result = if write {
            file.try_lock()
        } else {
            file.try_lock_shared()
        };
        result.map_err(|_| store_error("session is in use by another writer"))?;
        Ok(file)
    }

    fn body(&self, id: &SessionId, write: bool) -> Result<File, AgentError> {
        check_directory(&self.root.join("sessions"))?;
        let dir = self.directory(id);
        check_directory(&dir)?;
        existing(&dir.join(EVENTS), write)
    }

    fn check_writer(&self, log: &Log) -> Result<(), AgentError> {
        if log.uncertain {
            return Err(store_error("session requires recovery; reopen the store"));
        }
        let meta =
            fs::symlink_metadata(self.directory(&log.entry.id).join(EVENTS)).map_err(io_error)?;
        if !log.matches(&meta) || meta.nlink() != 1 || !meta.is_file() {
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
            self.check_writer(&writer.log)?;
            return f(&writer.log);
        }
        let _lease = self.lease(id, false)?;
        let entry = self
            .index()?
            .find(id)?
            .ok_or_else(session_unavailable_error)?;
        let file = self.body(id, false)?;
        let meta = private(&file)?;
        let mut cache = self.read_cache.lock().map_err(|_| invalid())?;
        if let Some(log) = cache.as_ref()
            && log.entry == entry
            && log.matches(&meta)
        {
            return f(log);
        }
        *cache = Some(Log::open(file, entry, false)?);
        f(cache.as_ref().ok_or_else(invalid)?)
    }

    fn acquire(
        &mut self,
        id: &SessionId,
        create: Option<&SessionCheckpoint>,
    ) -> Result<bool, AgentError> {
        if let Some(writer) = self.writers.get(id) {
            self.check_writer(&writer.log)?;
            return Ok(false);
        }
        let lease = self.lease(id, true)?;
        let found = self.index()?.find(id)?;
        let created = found.is_none();
        let entry = if let Some(entry) = found {
            entry
        } else {
            let cp = create.ok_or_else(session_unavailable_error)?;
            check_directory(&self.root.join("sessions"))?;
            prepare_directory(&self.directory(id))?;
            sync_directory(&self.root.join("sessions"))?;
            self.publish(id, None, Some(cp), None)?
                .ok_or_else(invalid)?
        };
        let log = Log::open(self.body(id, true)?, entry, true)?;
        self.writers
            .insert(id.clone(), Writer { log, _lease: lease });
        Ok(created)
    }

    fn writer(&mut self, id: &SessionId) -> Result<&mut Log, AgentError> {
        self.acquire(id, None)?;
        Ok(&mut self.writers.get_mut(id).ok_or_else(invalid)?.log)
    }

    /// Called by the owner only after the last storage worker has finished.
    pub fn close_session(&mut self, id: &SessionId) {
        self.provisional.remove(id);
        self.writers.remove(id);
    }

    pub fn metadata(&self, id: &SessionId) -> Result<Option<SessionMetadata>, AgentError> {
        Ok(self.index()?.find(id)?.map(|e| SessionMetadata {
            session: e.id,
            logical_revision: e.revision,
        }))
    }
}

impl SessionStore for AppendOnlySessionStore {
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
        Ok(self.list_page(None, limit)?.sessions)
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
        let _lease = self.lease(id, true)?;
        let entry = self
            .index()?
            .find(id)?
            .ok_or_else(session_unavailable_error)?;
        Log::open(self.body(id, false)?, entry.clone(), false)?;
        self.publish(id, Some(&entry), None, None)?;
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
        self.writer(record.session())?.append(&encode_event(
            "source_batch",
            Value::Array(vec![source_record_value(record)]),
        )?)
    }

    fn append_source_items(
        &mut self,
        id: &SessionId,
        run: &RunId,
        items: &[ModelContextItem],
    ) -> Result<u64, AgentError> {
        self.writer(id)?.append_items(run, items)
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

#[cfg(test)]
mod tests;
