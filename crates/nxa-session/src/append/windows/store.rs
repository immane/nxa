//! Runtime and maintenance access to a managed Windows revision-6 store.

use super::transaction::{self, Pending};
use super::*;
use nxa_core::store::SessionMetadata;
use nxa_core::{
    AgentError, ModelContextItem, RunId, SessionCheckpoint, SessionId, SessionStore, SourceRecord,
    ToolIntentRecord, ToolOutcomeRecord,
};
use nxa_windows::ntfs::{FileStamp, PrivateDirectory, PrivateGuard};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Normal,
    Maintenance,
}

struct Writer {
    log: Option<Log<()>>,
    stamp: FileStamp,
    bindings: Cell<FileStamp>,
    lease: PrivateGuard,
    uncertain: bool,
}

pub struct WindowsManagedStore {
    core: WindowsHistoryInspection,
    mode: Mode,
    project: Option<String>,
    writers: HashMap<SessionId, Mutex<Writer>>,
    provisional: HashSet<SessionId>,
}

struct AppendSummary {
    last: u64,
}

impl WindowsHistoryInspection {
    fn locks_dir(&self, create: bool) -> Result<PrivateDirectory, AgentError> {
        let directory = self.directory();
        if create {
            directory.open_child(OsStr::new("locks")).map_err(access)
        } else {
            directory
                .open_existing_child(OsStr::new("locks"))
                .map_err(access)
        }
    }

    fn session_guard(
        &self,
        id: &SessionId,
        exclusive: bool,
        create: bool,
    ) -> Result<PrivateGuard, AgentError> {
        let locks = self.locks_dir(false)?;
        let name = format!("{}.lock", session_hex(id));
        locks
            .try_guard(OsStr::new(&name), exclusive, create)
            .map_err(access)
    }

    fn session_dir(&self, id: &SessionId, create: bool) -> Result<PrivateDirectory, AgentError> {
        let directory = self.directory();
        let sessions = directory
            .open_existing_child(OsStr::new("sessions"))
            .map_err(access)?;
        let name = session_hex(id);
        match sessions.open_existing_child(OsStr::new(&name)) {
            Ok(child) => Ok(child),
            Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
                let child = sessions.open_child(OsStr::new(&name)).map_err(access)?;
                sessions.sync_namespace().map_err(io_error)?;
                Ok(child)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(access(error)),
            Err(error) => Err(access(error)),
        }
    }

    fn index_guard(
        &self,
        exclusive: bool,
        create: bool,
        retry: bool,
    ) -> Result<PrivateGuard, AgentError> {
        let directory = self.directory();
        let deadline = retry.then(|| Instant::now() + Duration::from_secs(2));
        loop {
            match directory.try_guard(OsStr::new("index.lock"), exclusive, create) {
                Ok(guard) => return Ok(guard),
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && deadline.is_some_and(|deadline| Instant::now() < deadline) =>
                {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => return Err(access(error)),
            }
        }
    }
}

impl WindowsManagedStore {
    pub fn open(project: &Path) -> Result<Self, AgentError> {
        let binding =
            nxa_windows::app_data::AppData::bind_checkout(project).map_err(open::open_error)?;
        let managed = binding.open_managed_v6().map_err(open::open_error)?;
        let checkout = managed
            .coordinate(nxa_windows::app_data::CheckoutMode::Normal)
            .map_err(open::open_error)?;
        let mut store = Self {
            core: WindowsHistoryInspection::new(checkout),
            mode: Mode::Normal,
            project: Some("default".to_owned()),
            writers: HashMap::new(),
            provisional: HashSet::new(),
        };
        store.initialize()?;
        Ok(store)
    }

    #[cfg(feature = "test-hooks")]
    pub fn open_at_for_tests(local_appdata: &Path, project: &Path) -> Result<Self, AgentError> {
        let binding =
            nxa_windows::app_data::AppData::bind_checkout_at_for_tests(local_appdata, project)
                .map_err(open::open_error)?;
        let managed = binding.open_managed_v6().map_err(open::open_error)?;
        let checkout = managed
            .coordinate(nxa_windows::app_data::CheckoutMode::Normal)
            .map_err(open::open_error)?;
        let mut store = Self {
            core: WindowsHistoryInspection::new(checkout),
            mode: Mode::Normal,
            project: Some("default".to_owned()),
            writers: HashMap::new(),
            provisional: HashSet::new(),
        };
        store.initialize()?;
        Ok(store)
    }

    pub fn open_maintenance(project: &Path) -> Result<Self, AgentError> {
        let binding =
            nxa_windows::app_data::AppData::bind_checkout(project).map_err(open::open_error)?;
        let managed = binding.inspect_existing().map_err(open::open_error)?;
        let checkout = managed
            .coordinate(nxa_windows::app_data::CheckoutMode::Maintenance)
            .map_err(open::open_error)?;
        let store = Self {
            core: WindowsHistoryInspection::new(checkout),
            mode: Mode::Maintenance,
            project: Some("default".to_owned()),
            writers: HashMap::new(),
            provisional: HashSet::new(),
        };
        transaction::require_no_pending(store.core.directory())?;
        transaction::validate_pair_all(store.core.directory())?;
        Ok(store)
    }

    #[cfg(test)]
    pub(super) fn from_coordinated(
        checkout: nxa_windows::app_data::CoordinatedV6,
        mode: Mode,
    ) -> Result<Self, AgentError> {
        let mut store = Self {
            core: WindowsHistoryInspection::new(checkout),
            mode,
            project: Some("default".to_owned()),
            writers: HashMap::new(),
            provisional: HashSet::new(),
        };
        if mode == Mode::Normal {
            store.initialize()?;
        } else {
            transaction::require_no_pending(store.core.directory())?;
            transaction::validate_pair_all(store.core.directory())?;
        }
        Ok(store)
    }

    #[cfg(test)]
    pub(super) fn from_fixture(directory: PrivateDirectory, key: &str) -> Result<Self, AgentError> {
        let mut store = Self {
            core: inspect_fixture(directory, key),
            mode: Mode::Normal,
            project: Some("default".to_owned()),
            writers: HashMap::new(),
            provisional: HashSet::new(),
        };
        store.initialize()?;
        Ok(store)
    }

    fn initialize(&mut self) -> Result<(), AgentError> {
        let directory = self.core.directory();
        let pending_before = transaction::read_pending(directory)?.is_some();
        // Inspect the v6 directory before creating any new entry when the
        // index is absent and no pending transaction owns recovery. A clean
        // checkout may initialize; anything else is refused untouched.
        if !pending_before && transaction::open_file(directory, index::INDEX)?.is_none() {
            let listing = directory.list(16).map_err(access)?;
            if listing.truncated || listing.scanned != listing.entries.len() {
                return Err(store_error(
                    "unsupported Windows session store layout; back up any legacy history and reset",
                ));
            }
            for entry in &listing.entries {
                if entry.is_dir
                    || !matches!(
                        entry.name.to_str(),
                        Some("checkout.lock" | "index.lock" | index::BINDINGS)
                    )
                {
                    return Err(store_error(
                        "unsupported Windows session store layout; back up any legacy history and reset",
                    ));
                }
            }
            if let Some(bytes) = directory
                .read(OsStr::new(index::BINDINGS), 16)
                .map_err(access)?
                && bytes != b"{\n}\n"
            {
                return Err(invalid());
            }
        }
        let index = self.core.index_guard(true, true, true)?;
        let recovering = transaction::read_pending(directory)?.is_some();
        if !recovering {
            if transaction::open_file(directory, index::INDEX)?.is_none() {
                if transaction::open_file(directory, index::BINDINGS)?.is_none() {
                    transaction::publish_new_bytes(directory, index::BINDINGS, b"{\n}\n")?;
                }
                let mut empty = index::header(0);
                empty.push_str("]\n");
                transaction::publish_new_bytes(directory, index::INDEX, empty.as_bytes())?;
            } else {
                transaction::validate_pair_all(directory)?;
            }
            directory
                .open_child(OsStr::new("sessions"))
                .map_err(access)?;
            directory.open_child(OsStr::new("locks")).map_err(access)?;
            directory.sync_namespace().map_err(io_error)?;
        }
        drop(index);
        // Recover one pending transaction at a time using the lock order
        // checkout guard -> session lease -> metadata lock.
        loop {
            let Some(pending_file) = transaction::read_pending(directory)? else {
                if recovering {
                    transaction::validate_pair_all(directory)?;
                }
                return Ok(());
            };
            let id = pending_file.pending.id()?.clone();
            let lease = self.core.session_guard(&id, true, false)?;
            let index = self.core.index_guard(true, false, true)?;
            let Some(current) = transaction::read_pending(directory)? else {
                drop(index);
                drop(lease);
                continue;
            };
            if current.bytes != pending_file.bytes {
                drop(index);
                drop(lease);
                continue;
            }
            transaction::resolve_pending(directory, &current.pending)?;
            drop(index);
            drop(lease);
            return self.initialize();
        }
    }

    fn binding_stamp(&self) -> Result<FileStamp, AgentError> {
        let stream =
            transaction::open_file(self.core.directory(), index::BINDINGS)?.ok_or_else(invalid)?;
        stream.stamp().map_err(io_error)
    }

    fn check_bindings(&self, id: &SessionId, writer: &Writer) -> Result<(), AgentError> {
        let current = self.binding_stamp()?;
        if current != writer.bindings.get() {
            let entry = self.core.lookup(id)?;
            let log = writer.log.as_ref().ok_or_else(invalid)?;
            if entry.as_ref() != Some(&log.entry) {
                return Err(session_unavailable_error());
            }
            writer.bindings.set(current);
        }
        Ok(())
    }

    fn verify_writer(&self, id: &SessionId) -> Result<(), AgentError> {
        let cell = self.writers.get(id).ok_or_else(session_unavailable_error)?;
        let writer = cell.lock().map_err(|_| invalid())?;
        if writer.uncertain {
            return Err(store_error("session requires recovery; reopen the store"));
        }
        self.check_bindings(id, &writer)
    }

    fn ensure_writer(&mut self, id: &SessionId) -> Result<(), AgentError> {
        if self.writers.contains_key(id) {
            return self.verify_writer(id);
        }
        if self.mode != Mode::Normal {
            return Err(store_error("session store is not writable for session use"));
        }
        let entry = self
            .core
            .lookup(id)?
            .ok_or_else(session_unavailable_error)?;
        let lease = self.core.session_guard(id, true, false)?;
        let directory = self.core.session_dir(id, false)?;
        let (log, stamp) = transaction::open_writer_state(&directory, &entry)?;
        let bindings = self.binding_stamp()?;
        self.writers.insert(
            id.clone(),
            Mutex::new(Writer {
                log: Some(log),
                stamp,
                bindings: Cell::new(bindings),
                lease,
                uncertain: false,
            }),
        );
        Ok(())
    }

    fn writer_last(&self, id: &SessionId) -> Result<u64, AgentError> {
        let cell = self.writers.get(id).ok_or_else(session_unavailable_error)?;
        let writer = cell.lock().map_err(|_| invalid())?;
        writer.log.as_ref().map(|log| log.last).ok_or_else(invalid)
    }

    fn mark_uncertain(&self, id: &SessionId) {
        if let Some(cell) = self.writers.get(id)
            && let Ok(mut writer) = cell.lock()
        {
            writer.uncertain = true;
        }
    }

    fn read<T>(
        &self,
        id: &SessionId,
        visit: impl FnOnce(&Log) -> Result<T, AgentError>,
    ) -> Result<T, AgentError> {
        if let Some(cell) = self.writers.get(id) {
            let mut writer = cell.lock().map_err(|_| invalid())?;
            if writer.uncertain {
                return Err(store_error("session requires recovery; reopen the store"));
            }
            self.check_bindings(id, &writer)?;
            let directory = self.core.session_dir(id, false)?;
            let stream =
                transaction::open_file(&directory, transaction::BODY)?.ok_or_else(invalid)?;
            let file = DataFile::new(stream);
            let stamp = private(&file)?;
            if stamp.raw() != writer.stamp {
                return Err(invalid());
            }
            let detached = writer.log.take().ok_or_else(invalid)?;
            let attached = detached.with_file(file);
            let result = visit(&attached);
            let detached = attached.with_file(());
            writer.log = Some(detached);
            return result;
        }
        self.core.read(id, visit)
    }

    fn append_event(&mut self, id: &SessionId, bytes: &[u8]) -> Result<AppendSummary, AgentError> {
        self.ensure_writer(id)?;
        let directory = self.core.session_dir(id, false)?;
        let (validated, old_entry, writer_stamp, old_end) = {
            let cell = self.writers.get(id).ok_or_else(session_unavailable_error)?;
            let mut writer = cell.lock().map_err(|_| invalid())?;
            if writer.uncertain {
                return Err(store_error("session requires recovery; reopen the store"));
            }
            self.check_bindings(id, &writer)?;
            let stream =
                transaction::open_file(&directory, transaction::BODY)?.ok_or_else(invalid)?;
            let file = DataFile::new(stream);
            let stamp = private(&file)?;
            if stamp.raw() != writer.stamp {
                return Err(invalid());
            }
            let detached = writer.log.take().ok_or_else(invalid)?;
            let attached = detached.with_file(file);
            let result = attached.validate_event(bytes);
            let detached = attached.with_file(());
            writer.log = Some(detached);
            let validated = result?;
            let log = writer.log.as_ref().ok_or_else(invalid)?;
            (validated, log.entry.clone(), writer.stamp, log.end)
        };

        let metadata = validated.after_entry(&old_entry);
        if metadata.is_none() {
            let duplicate = validated.is_duplicate();
            let next_stamp = match transaction::append_body_bytes(
                &directory,
                writer_stamp,
                old_end,
                if duplicate { &[] } else { bytes },
            ) {
                Ok(stamp) => stamp,
                Err(error) => {
                    self.mark_uncertain(id);
                    return Err(error);
                }
            };
            let cell = self.writers.get(id).ok_or_else(session_unavailable_error)?;
            let mut writer = cell.lock().map_err(|_| invalid())?;
            let last = {
                let log = writer.log.as_mut().ok_or_else(invalid)?;
                if !duplicate {
                    log.commit_event(validated);
                    log.warning |= old_end < log.threshold && log.end >= log.threshold;
                }
                log.set_stamp(Stamp::from_raw(next_stamp));
                log.last
            };
            writer.stamp = next_stamp;
            return Ok(AppendSummary { last });
        }

        let after = metadata.expect("metadata transition");
        let metadata_dir = self.core.directory();
        let _index = self.core.index_guard(true, true, true)?;
        if transaction::read_pending(metadata_dir)?.is_some() {
            return Err(store_error(
                "session publication requires recovery; reopen the store",
            ));
        }
        let epoch = transaction::file_epoch(metadata_dir, index::INDEX)?.ok_or_else(invalid)?;
        transaction::stage_metadata(metadata_dir, epoch, id, Some(&old_entry), Some(&after))?;
        let pending = Pending {
            epoch,
            offset: old_end,
            before: Some(old_entry.clone()),
            after: Some(after.clone()),
        };
        if let Err(error) = transaction::write_pending(metadata_dir, &pending) {
            let _ = transaction::retire_named(metadata_dir, index::STAGED);
            return Err(error);
        }
        let next_stamp =
            match transaction::append_body_bytes(&directory, writer_stamp, old_end, bytes) {
                Ok(stamp) => stamp,
                Err(error) => {
                    self.mark_uncertain(id);
                    return Err(error);
                }
            };
        if let Err(error) = transaction::resolve_pending(metadata_dir, &pending) {
            self.mark_uncertain(id);
            return Err(error);
        }
        let cell = self.writers.get(id).ok_or_else(session_unavailable_error)?;
        let mut writer = cell.lock().map_err(|_| invalid())?;
        let last = {
            let log = writer.log.as_mut().ok_or_else(invalid)?;
            log.commit_event(validated);
            log.entry = after;
            log.set_stamp(Stamp::from_raw(next_stamp));
            log.warning |= old_end < log.threshold && log.end >= log.threshold;
            log.last
        };
        writer.stamp = next_stamp;
        Ok(AppendSummary { last })
    }

    fn create_session(&mut self, cp: &SessionCheckpoint) -> Result<(), AgentError> {
        if self.mode != Mode::Normal {
            return Err(store_error("session store is not writable for session use"));
        }
        let id = cp.session().clone();
        if self.core.lookup(&id)?.is_some() {
            return Err(store_error("session already exists"));
        }
        let locks = self.core.locks_dir(false)?;
        let lease = self.core.session_guard(&id, true, true)?;
        locks.sync_namespace().map_err(io_error)?;
        let metadata_dir = self.core.directory();
        let _index = self.core.index_guard(true, true, true)?;
        if transaction::read_pending(metadata_dir)?.is_some() {
            return Err(store_error(
                "session publication requires recovery; reopen the store",
            ));
        }
        let epoch = transaction::file_epoch(metadata_dir, index::INDEX)?.ok_or_else(invalid)?;
        if !transaction::validate_pair_names(
            metadata_dir,
            index::INDEX,
            index::BINDINGS,
            epoch,
            &id,
            None,
        )? {
            return Err(session_unavailable_error());
        }
        let entry = Entry {
            id: id.clone(),
            generation: epoch.checked_add(1).ok_or_else(invalid)?,
            revision: cp.logical_revision(),
            project: "default".to_owned(),
            title: None,
        };
        let session_dir = self.core.session_dir(&id, true)?;
        let checkpoint_bytes = log::encode_event("checkpoint", checkpoint_value(cp))?;
        transaction::stage_create_body(&session_dir, &entry, &checkpoint_bytes)?;
        let staged = transaction::stage_metadata(metadata_dir, epoch, &id, None, Some(&entry));
        if let Err(error) = staged {
            let _ = transaction::retire_named(&session_dir, index::INITIAL);
            return Err(error);
        }
        let pending = Pending {
            epoch,
            offset: 0,
            before: None,
            after: Some(entry.clone()),
        };
        if let Err(error) = transaction::write_pending(metadata_dir, &pending) {
            let _ = transaction::retire_named(&session_dir, index::INITIAL);
            let _ = transaction::retire_named(metadata_dir, index::STAGED);
            let _ = transaction::retire_named(metadata_dir, index::PROJECTS_NEW);
            return Err(error);
        }
        transaction::resolve_pending(metadata_dir, &pending)?;
        let (log, stamp) = transaction::open_writer_state(&session_dir, &entry)?;
        let bindings = self.binding_stamp()?;
        self.writers.insert(
            id,
            Mutex::new(Writer {
                log: Some(log),
                stamp,
                bindings: Cell::new(bindings),
                lease,
                uncertain: false,
            }),
        );
        Ok(())
    }

    pub fn close_session(&mut self, id: &SessionId) {
        self.provisional.remove(id);
        self.writers.remove(id);
    }

    pub fn session_metadata_page(
        &self,
        cursor: Option<&SessionCursor>,
        limit: usize,
    ) -> Result<Value, AgentError> {
        let page = self.core.list_page(cursor, limit)?;
        let mut result = json!({"next_cursor": page.next.map(|c| c.encode())});
        let mut sessions = Vec::with_capacity(page.sessions.len());
        for (meta, project) in page.sessions.iter().zip(page.projects) {
            sessions.push(json!({
                "session": meta.session.as_str(),
                "project": project,
                "logical_revision": meta.logical_revision,
            }));
        }
        result["sessions"] = Value::Array(sessions);
        Ok(result)
    }

    pub fn records(&self, id: &SessionId, after: u64, limit: usize) -> Result<Value, AgentError> {
        self.core.records(id, after, limit)
    }

    pub fn preview_delete(
        &self,
        id: &SessionId,
        selected: &[u64],
        expected_version: Option<&str>,
    ) -> Result<Value, AgentError> {
        self.core.preview_delete(id, selected, expected_version)
    }

    /// Presentation-only desktop selection beside this verified checkout's
    /// v6 store. The caller must validate any returned session ID in this
    /// store before opening it.
    pub fn desktop_selection(&self) -> Result<WindowsDesktopSelection, AgentError> {
        let directory = self
            .core
            .checkout_directory()
            .ok_or_else(|| store_error("private Windows desktop selection is unavailable"))?;
        WindowsDesktopSelection::open(directory)
            .map_err(|_| store_error("private Windows desktop selection is unavailable"))
    }

    pub fn delete_records(
        &mut self,
        id: &SessionId,
        selected: &[u64],
        version: Option<&str>,
    ) -> Result<Value, AgentError> {
        let Some(version) = version else {
            return self.core.preview_delete(id, selected, None);
        };
        let entry = self
            .core
            .lookup(id)?
            .ok_or_else(session_unavailable_error)?;
        let writer = self.writers.remove(id);
        let _lease = match writer {
            Some(cell) => {
                let writer = cell.into_inner().map_err(|_| invalid())?;
                if writer.uncertain {
                    return Err(store_error("session requires recovery; reopen the store"));
                }
                Some(writer.lease)
            }
            None => Some(self.core.session_guard(id, true, false)?),
        };
        let directory = self.core.session_dir(id, false)?;
        let metadata_dir = self.core.directory();
        let _index = self.core.index_guard(true, true, true)?;
        if transaction::read_pending(metadata_dir)?.is_some() {
            return Err(store_error(
                "session publication requires recovery; reopen the store",
            ));
        }
        let epoch = transaction::file_epoch(metadata_dir, index::INDEX)?.ok_or_else(invalid)?;
        if !transaction::validate_pair_names(
            metadata_dir,
            index::INDEX,
            index::BINDINGS,
            epoch,
            id,
            Some(&entry),
        )? {
            return Err(session_unavailable_error());
        }
        let stream = transaction::open_file(&directory, transaction::BODY)?.ok_or_else(invalid)?;
        let log = Log::fold(DataFile::new(stream), entry.clone())?;
        let current = self.core.version(&log);
        if version != current {
            return Err(store_error("stale version; preview again"));
        }
        let mut plan = log::rewrite::Plan::build(&log, selected)?;
        let target = Entry {
            id: id.clone(),
            generation: epoch.checked_add(1).ok_or_else(invalid)?,
            revision: plan.revision(),
            project: entry.project.clone(),
            title: plan.title(),
        };
        let stamp = transaction::stage_rewrite_body(&directory, &plan, &target)?;
        if let Err(error) = transaction::validate_staged_rewrite(&directory, &plan, &target) {
            let _ = transaction::retire_named(&directory, index::INITIAL);
            return Err(error);
        }
        let removed = plan.removed().to_vec();
        let temporary = stamp.size();
        let original = log.end;
        drop(plan);
        drop(log);
        if let Err(error) =
            transaction::stage_metadata(metadata_dir, epoch, id, Some(&entry), Some(&target))
        {
            let _ = transaction::retire_named(&directory, index::INITIAL);
            return Err(error);
        }
        let pending = Pending {
            epoch,
            offset: 0,
            before: Some(entry),
            after: Some(target),
        };
        if let Err(error) = transaction::write_pending(metadata_dir, &pending) {
            let _ = transaction::retire_named(&directory, index::INITIAL);
            let _ = transaction::retire_named(metadata_dir, index::STAGED);
            return Err(error);
        }
        transaction::resolve_pending(metadata_dir, &pending)?;
        Ok(json!({
            "version": current,
            "sequences": removed,
            "temporary_bytes": temporary,
            "original_bytes": original,
            "change_bytes": temporary as i64 - original as i64,
            "applied": true,
        }))
    }
}

impl SessionStore for WindowsManagedStore {
    fn project_store(
        &self,
        project: Option<&str>,
    ) -> Result<Option<Box<dyn SessionStore + Send>>, AgentError> {
        let project = project.or(self.project.as_deref()).unwrap_or("default");
        if project != "default" {
            return Err(store_error(
                "named projects require an explicit verified checkout mapping on Windows",
            ));
        }
        Ok(Some(Box::new(Self {
            core: self.core.fork(),
            mode: self.mode,
            project: Some("default".to_owned()),
            writers: HashMap::new(),
            provisional: HashSet::new(),
        })))
    }

    fn indexed(&self) -> bool {
        true
    }

    fn saved_identity(&self, id: &SessionId) -> Result<Option<(String, u64, u64)>, AgentError> {
        Ok(self
            .core
            .lookup(id)?
            .map(|entry| (entry.project, entry.revision, entry.generation)))
    }

    fn list_page(
        &self,
        cursor: Option<&SessionCursor>,
        limit: usize,
    ) -> Result<SessionPage, AgentError> {
        self.core.list_page(cursor, limit)
    }

    fn take_size_warning(&mut self, id: &SessionId) -> bool {
        self.writers
            .get_mut(id)
            .and_then(|cell| cell.get_mut().ok())
            .and_then(|writer| writer.log.as_mut())
            .is_some_and(|log| std::mem::take(&mut log.warning))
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
        let id = cp.session().clone();
        if self.writers.contains_key(&id) {
            self.verify_writer(&id)?;
            return Ok(false);
        }
        if self.core.lookup(&id)?.is_some() {
            self.ensure_writer(&id)?;
            let nonempty = self
                .writers
                .get(&id)
                .and_then(|cell| cell.lock().ok())
                .and_then(|writer| {
                    writer
                        .log
                        .as_ref()
                        .map(|log| log.last != 0 || !log.checkpoint.messages().is_empty())
                })
                .unwrap_or(false);
            if nonempty {
                self.close_session(&id);
            }
            return Ok(false);
        }
        self.create_session(cp)?;
        Ok(true)
    }

    fn prepare_restore(&mut self, id: &SessionId) -> Result<(), AgentError> {
        if !self.writers.contains_key(id) {
            self.ensure_writer(id)?;
            self.provisional.insert(id.clone());
        }
        Ok(())
    }

    fn finish_restore(&mut self, id: &SessionId, accepted: bool) {
        if self.provisional.remove(id) && !accepted {
            self.close_session(id);
        }
    }

    fn save_checkpoint(&mut self, cp: &SessionCheckpoint) -> Result<(), AgentError> {
        let id = cp.session().clone();
        if !self.writers.contains_key(&id) && self.core.lookup(&id)?.is_none() {
            return self.create_session(cp);
        }
        self.ensure_writer(&id)?;
        {
            let cell = self
                .writers
                .get(&id)
                .ok_or_else(session_unavailable_error)?;
            let writer = cell.lock().map_err(|_| invalid())?;
            if writer.uncertain {
                return Err(store_error("session requires recovery; reopen the store"));
            }
            let log = writer.log.as_ref().ok_or_else(invalid)?;
            if log.checkpoint == *cp {
                return Ok(());
            }
            if cp.logical_revision() <= log.entry.revision {
                return Err(store_error("stale or conflicting session checkpoint"));
            }
        }
        let bytes = log::encode_event("checkpoint", checkpoint_value(cp))?;
        let _ = self.append_event(&id, &bytes)?;
        Ok(())
    }

    fn delete_session(&mut self, id: &SessionId) -> Result<(), AgentError> {
        let entry = self
            .core
            .lookup(id)?
            .ok_or_else(session_unavailable_error)?;
        let writer = self.writers.remove(id);
        let _lease = match writer {
            Some(cell) => {
                let writer = cell.into_inner().map_err(|_| invalid())?;
                if writer.uncertain {
                    return Err(store_error("session requires recovery; reopen the store"));
                }
                Some(writer.lease)
            }
            None => Some(self.core.session_guard(id, true, false)?),
        };
        let metadata_dir = self.core.directory();
        let _index = self.core.index_guard(true, true, true)?;
        if transaction::read_pending(metadata_dir)?.is_some() {
            return Err(store_error(
                "session publication requires recovery; reopen the store",
            ));
        }
        let epoch = transaction::file_epoch(metadata_dir, index::INDEX)?.ok_or_else(invalid)?;
        if !transaction::validate_pair_names(
            metadata_dir,
            index::INDEX,
            index::BINDINGS,
            epoch,
            id,
            Some(&entry),
        )? {
            return Err(session_unavailable_error());
        }
        let directory = self.core.session_dir(id, true)?;
        let _ = transaction::fold_file(&directory, transaction::BODY, &entry)?;
        transaction::stage_metadata(metadata_dir, epoch, id, Some(&entry), None)?;
        let pending = Pending {
            epoch,
            offset: 0,
            before: Some(entry),
            after: None,
        };
        if let Err(error) = transaction::write_pending(metadata_dir, &pending) {
            let _ = transaction::retire_named(metadata_dir, index::STAGED);
            let _ = transaction::retire_named(metadata_dir, index::PROJECTS_NEW);
            return Err(error);
        }
        transaction::resolve_pending(metadata_dir, &pending)?;
        self.provisional.remove(id);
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
        let bytes = log::encode_event("intent", intent_value(intent))?;
        self.append_event(id, &bytes)?;
        Ok(())
    }

    fn record_session_outcome(
        &mut self,
        id: &SessionId,
        outcome: &ToolOutcomeRecord,
    ) -> Result<(), AgentError> {
        let bytes = log::encode_event("outcome", outcome_value(outcome))?;
        self.append_event(id, &bytes)?;
        Ok(())
    }

    fn append_source_record(&mut self, record: &SourceRecord) -> Result<(), AgentError> {
        let bytes = log::encode_event(
            "source_batch",
            Value::Array(vec![source_record_value(record)]),
        )?;
        self.append_event(record.session(), &bytes)?;
        Ok(())
    }

    fn append_source_items(
        &mut self,
        id: &SessionId,
        run: &RunId,
        items: &[ModelContextItem],
    ) -> Result<u64, AgentError> {
        self.ensure_writer(id)?;
        if items.is_empty() {
            return self.writer_last(id);
        }
        let bytes = {
            let cell = self.writers.get(id).ok_or_else(session_unavailable_error)?;
            let writer = cell.lock().map_err(|_| invalid())?;
            let log = writer.log.as_ref().ok_or_else(invalid)?;
            log.encode_items(run, items)?
        };
        let summary = self.append_event(id, &bytes)?;
        Ok(summary.last)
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
        if self.writers.contains_key(id) {
            return self
                .read(id, |log| log.window(max_items, max_bytes))
                .map(Some);
        }
        self.core.restore_window(id, max_items, max_bytes).map(Some)
    }
}
