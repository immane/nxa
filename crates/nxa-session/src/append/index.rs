use super::*;
#[cfg(unix)]
use host::remove_if_present;
use std::io::{Seek, SeekFrom};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub id: SessionId,
    pub generation: u64,
    pub revision: u64,
    pub project: String,
    pub title: Option<String>,
}

impl Entry {
    #[cfg(unix)]
    fn index_value(&self) -> Value {
        json!({"session":self.id.as_str(),"generation":self.generation,"logical_revision":self.revision,"title":self.title})
    }

    #[cfg(unix)]
    pub(super) fn value(&self) -> Value {
        let mut value = self.index_value();
        value["project"] = Value::String(self.project.clone());
        value
    }

    #[cfg(unix)]
    fn parse(value: &Value) -> Result<Self, AgentError> {
        check_keys(
            value,
            &[
                "session",
                "generation",
                "logical_revision",
                "project",
                "title",
            ],
        )?;
        Self::from_fields(value, field(value, "project")?)
    }

    fn from_fields(value: &Value, project: &Value) -> Result<Self, AgentError> {
        Ok(Self {
            id: SessionId::new(string(field(value, "session")?)?).map_err(|_| invalid())?,
            generation: number(field(value, "generation")?)?,
            revision: number(field(value, "logical_revision")?)?,
            project: project_id(string(project)?)?,
            title: match field(value, "title")? {
                Value::Null => None,
                Value::String(s) if !s.is_empty() && s.chars().count() <= 81 => Some(s.clone()),
                _ => return Err(invalid()),
            },
        })
    }
}

pub(super) fn project_id(id: String) -> Result<String, AgentError> {
    if id != "default"
        && !id.strip_prefix("project-").is_some_and(|digits| {
            digits.bytes().all(|b| b.is_ascii_digit()) && digits.parse::<u64>().is_ok_and(|n| n > 0)
        })
    {
        return Err(store_error("invalid session project"));
    }
    Ok(id)
}

// A JSON array with a format header and one sorted object per subsequent
// line. Readers pin the descriptor, not the lock, while scanning metadata.
pub(super) struct Index {
    input: BufReader<host::DataFile>,
    bindings: BufReader<host::DataFile>,
    pub epoch: u64,
    previous: Option<SessionId>,
}

#[cfg(unix)]
pub(super) fn header(epoch: u64) -> String {
    format!("[{{\"revision\":{REVISION},\"epoch\":{epoch}}}\n")
}

fn line(input: &mut BufReader<host::DataFile>) -> Result<Vec<u8>, AgentError> {
    let mut buf = Vec::new();
    input
        .take(4097)
        .read_until(b'\n', &mut buf)
        .map_err(io_error)?;
    if buf.len() > 4096 || buf.pop() != Some(b'\n') {
        return Err(invalid());
    }
    Ok(buf)
}

impl Index {
    #[cfg(unix)]
    fn open_header(root: &host::Directory) -> Result<(BufReader<host::DataFile>, u64), AgentError> {
        Self::read_header(existing(&root.join(INDEX), false)?)
    }

    pub(super) fn read_header(
        file: host::DataFile,
    ) -> Result<(BufReader<host::DataFile>, u64), AgentError> {
        let mut input = BufReader::new(file);
        let first = line(&mut input)?;
        let header = document(first.strip_prefix(b"[").ok_or_else(invalid)?)?;
        check_keys(&header, &["revision", "epoch"])?;
        if number(field(&header, "revision")?)? != REVISION {
            return Err(invalid());
        }
        Ok((input, number(field(&header, "epoch")?)?))
    }

    #[cfg(unix)]
    pub fn open(root: &host::Directory) -> Result<Self, AgentError> {
        let (input, epoch) = Self::open_header(root)?;
        Self::with_bindings(&root.join(BINDINGS), input, epoch)
    }

    #[cfg(unix)]
    fn with_bindings(
        path: &host::Location,
        input: BufReader<host::DataFile>,
        epoch: u64,
    ) -> Result<Self, AgentError> {
        Self::read_bindings(existing(path, false)?, input, epoch)
    }

    pub(super) fn read_bindings(
        file: host::DataFile,
        input: BufReader<host::DataFile>,
        epoch: u64,
    ) -> Result<Self, AgentError> {
        let mut bindings = BufReader::new(file);
        if line(&mut bindings)? != b"{" {
            return Err(invalid());
        }
        Ok(Self {
            input,
            bindings,
            epoch,
            previous: None,
        })
    }

    fn next(&mut self) -> Result<Option<Entry>, AgentError> {
        let row = line(&mut self.input)?;
        let binding = line(&mut self.bindings)?;
        if row == b"]" {
            if binding != b"}"
                || !self.bindings.fill_buf().map_err(io_error)?.is_empty()
                || !self.input.fill_buf().map_err(io_error)?.is_empty()
            {
                return Err(invalid());
            }
            return Ok(None);
        }
        let data = document(row.strip_prefix(b",").ok_or_else(invalid)?)?;
        check_keys(
            &data,
            &["session", "generation", "logical_revision", "title"],
        )?;
        let id = field(&data, "session")?.as_str().ok_or_else(invalid)?;
        let pair = if self.previous.is_some() {
            binding.strip_prefix(b",").ok_or_else(invalid)?
        } else {
            &binding
        };
        let map = document(&[b"{", pair, b"}"].concat())?;
        check_keys(&map, &[id])?;
        let entry = Entry::from_fields(&data, field(&map, id)?)?;
        #[cfg(windows)]
        if entry.project != "default" {
            return Err(invalid());
        }
        if entry.generation == 0
            || entry.generation > self.epoch
            || self
                .previous
                .as_ref()
                .is_some_and(|prev| prev.as_str() >= entry.id.as_str())
        {
            return Err(invalid());
        }
        self.previous = Some(entry.id.clone());
        Ok(Some(entry))
    }

    pub fn find(
        mut self,
        id: &SessionId,
        validate_rest: bool,
    ) -> Result<Option<Entry>, AgentError> {
        let mut found = None;
        while let Some(row) = self.next()? {
            if row.id.as_str() < id.as_str() {
                continue;
            }
            if &row.id == id {
                found = Some(row);
            }
            if !validate_rest {
                break;
            }
        }
        Ok(found)
    }

    #[cfg(unix)]
    fn stage(
        mut self,
        path: &host::Location,
        id: &SessionId,
        old: Option<&Entry>,
        new: Option<&Entry>,
    ) -> Result<(), AgentError> {
        let mut output = host::stage(path)?;
        let mut bindings = if old.is_none() || new.is_none() {
            let path = path.with_file_name(PROJECTS_NEW);
            remove_if_present(&path)?;
            let mut file = host::stage(&path)?;
            file.write_all(b"{\n").map_err(io_error)?;
            Some(file)
        } else {
            None
        };
        output
            .write_all(header(self.epoch.checked_add(1).ok_or_else(invalid)?).as_bytes())
            .map_err(io_error)?;
        let mut replacement = new;
        let mut found = false;
        let mut separator = b"".as_slice();
        let mut emit = |row: &Entry| {
            if let Some(file) = bindings.as_mut() {
                file.write_all(separator).map_err(io_error)?;
                write_value(file, &json!(row.id.as_str()), b":")?;
                write_value(file, &json!(row.project), b"\n")?;
                separator = b",";
            }
            output.write_all(b",").map_err(io_error)?;
            write_value(&mut output, &row.index_value(), b"\n")
        };
        while let Some(row) = self.next()? {
            if row.id.as_str() >= id.as_str()
                && let Some(entry) = replacement.take()
            {
                emit(entry)?;
            }
            if &row.id == id {
                if Some(&row) != old {
                    return Err(invalid());
                }
                found = true;
            } else {
                emit(&row)?;
            }
        }
        if found != old.is_some() {
            return Err(invalid());
        }
        if let Some(entry) = replacement {
            emit(entry)?;
        }
        output.write_all(b"]\n").map_err(io_error)?;
        if let Some(mut file) = bindings {
            file.write_all(b"}\n").map_err(io_error)?;
            host::finish_stage(file)?;
        }
        host::finish_stage(output)
    }
}

pub(super) const INDEX: &str = "session-index.json";
pub(super) const PENDING: &str = "session-pending.json";
#[cfg(unix)]
const STAGED: &str = "index.new";
pub(super) const BINDINGS: &str = "session-projects.json";
#[cfg(unix)]
const PROJECTS_NEW: &str = "projects.new";
#[cfg(unix)]
const INITIAL: &str = "events.new";

#[cfg(unix)]
fn write_value(output: &mut host::Stage, value: &Value, suffix: &[u8]) -> Result<(), AgentError> {
    let bytes = serde_json::to_vec(value).map_err(|_| invalid())?;
    output
        .write_all(&bytes)
        .and_then(|_| output.write_all(suffix))
        .map_err(io_error)
}

#[cfg(unix)]
impl AppendOnlySessionStore {
    pub(super) fn initialize(&self) -> Result<(), AgentError> {
        let _lock = self.index_lock()?;
        self.ensure_index()?;
        let (input, epoch) = Index::open_header(&self.root)?;
        self.prepare_layout()?;
        let Some(bytes) = self.pending()? else {
            Index::with_bindings(&self.root.join(BINDINGS), input, epoch)?;
            return Ok(());
        };
        drop(input);
        drop(_lock);
        let data = document(&bytes)?;
        check_keys(&data, &["epoch", "before", "after", "offset"])?;
        let epoch = number(field(&data, "epoch")?)?;
        let offset = number(field(&data, "offset")?)?;
        let parse = |v: &Value| {
            if v.is_null() {
                Ok(None)
            } else {
                Entry::parse(v).map(Some)
            }
        };
        let before = parse(field(&data, "before")?)?;
        let after = parse(field(&data, "after")?)?;
        let id = &before.as_ref().or(after.as_ref()).ok_or_else(invalid)?.id;
        let _lease = self.lease(id, true)?;
        let _lock = self.index_lock()?;
        match self.pending()? {
            None => return Ok(()),
            Some(current) if current == bytes => {}
            _ => return Err(store_error("session publication changed; reopen the store")),
        }
        let dir = self.directory(id);
        check_directory(&dir)?;
        let next_epoch = epoch.checked_add(1).ok_or_else(invalid)?;
        let (input, current_epoch) = Index::open_header(&self.root)?;
        let published = current_epoch == next_epoch;
        if !published && current_epoch != epoch {
            return Err(invalid());
        }
        let bindings_changed = before.is_none() || after.is_none();
        let staged = dir.join(PROJECTS_NEW);
        let staged_bindings = published && bindings_changed && host::present(&staged)?;
        let bindings = if staged_bindings {
            staged
        } else {
            self.root.join(BINDINGS)
        };
        let current = Index::with_bindings(&bindings, input, current_epoch)?;
        if published {
            // Check the entire pair, including rows after the affected session,
            // before replacing the live bindings or clearing the marker.
            if current.find(id, true)? != after {
                return Err(invalid());
            }
        } else {
            // Staging validates the entire old pair and the exact before row.
            let staged = dir.join(STAGED);
            remove_if_present(&staged)?;
            current.stage(&staged, id, before.as_ref(), after.as_ref())?;
        }
        let path = dir.join(EVENTS);
        match (&before, &after) {
            (None, Some(entry)) if entry.generation == next_epoch && offset == 0 => {
                let stage = dir.join(INITIAL);
                if !host::present(&path)? {
                    if published {
                        return Err(invalid());
                    }
                    Log::fold(existing(&stage, false)?, entry.clone())?;
                    host::publish_stage(&stage, &path)?;
                }
                Log::fold(existing(&path, false)?, entry.clone())?;
            }
            (Some(old), Some(new))
                if old.id == new.id
                    && old.project == new.project
                    && new.generation == next_epoch
                    && old.generation <= epoch
                    && new.revision > old.revision
                    && offset == 0 =>
            {
                let stage = dir.join(INITIAL);
                if host::present(&stage)? {
                    if published {
                        return Err(invalid());
                    }
                    let original = Log::fold(existing(&path, false)?, old.clone())?;
                    let replacement = Log::fold(existing(&stage, false)?, new.clone())?;
                    original.verify_evidence(&replacement)?;
                    host::publish_stage(&stage, &path)?;
                }
                Log::fold(existing(&path, false)?, new.clone())?;
            }
            (Some(old), Some(new))
                if old.id == new.id
                    && old.generation == new.generation
                    && old.project == new.project
                    && ((old.revision < new.revision && old.title == new.title)
                        || (old.revision == new.revision
                            && old.title.is_none()
                            && new.title.is_some())) =>
            {
                if !log::recover_append(&path, old, new, offset, published)? {
                    remove_if_present(&dir.join(STAGED))?;
                    return self.clear_pending();
                }
            }
            (Some(old), None) if offset == 0 => {
                if host::present(&path)? {
                    Log::fold(existing(&path, false)?, old.clone())?;
                    remove_if_present(&path)?;
                }
            }
            _ => return Err(invalid()),
        }
        host::sync_parent(&dir)?;
        if staged_bindings {
            self.publish_bindings(&dir)?;
        } else if !published {
            self.publish_index(&dir, bindings_changed)?;
        }
        self.clear_pending()
    }

    fn pending(&self) -> Result<Option<Vec<u8>>, AgentError> {
        let Some(file) = host::optional(&self.root.join(PENDING))? else {
            return Ok(None);
        };
        private(&file)?;
        let mut bytes = Vec::new();
        file.take(4097).read_to_end(&mut bytes).map_err(io_error)?;
        if bytes.len() > 4096 {
            return Err(invalid());
        }
        Ok(Some(bytes))
    }

    fn clear_pending(&self) -> Result<(), AgentError> {
        remove_if_present(&self.root.join(PENDING))?;
        host::sync_parent(&self.root)
    }

    fn publish_bindings(&self, dir: &host::Directory) -> Result<(), AgentError> {
        let path = dir.join(PROJECTS_NEW);
        existing(&path, false)?;
        host::publish_stage(&path, &self.root.join(BINDINGS))?;
        host::sync_parent(&self.root)?;
        host::sync_parent(dir)
    }

    // Both normal publication and recovery have synced the body directory.
    fn publish_index(&self, dir: &host::Directory, bindings: bool) -> Result<(), AgentError> {
        host::publish_stage(&dir.join(STAGED), &self.root.join(INDEX))?;
        host::sync_parent(&self.root)?;
        if bindings {
            return self.publish_bindings(dir);
        }
        host::sync_parent(dir)
    }

    pub(super) fn index(&self) -> Result<Index, AgentError> {
        self.check_scope()?;
        let _lock = self.index_lock()?;
        self.current()
    }

    fn current(&self) -> Result<Index, AgentError> {
        if host::optional(&self.root.join(PENDING))?.is_some() {
            return Err(store_error(
                "session publication requires recovery; reopen the store",
            ));
        }
        Index::open(&self.root)
    }

    /// The caller holds the session lease. Only the compare-and-publish
    /// section is serialized; unrelated session appends never take this lock.
    pub(super) fn publish(
        &self,
        id: &SessionId,
        old: Option<&Entry>,
        cp: Option<&SessionCheckpoint>,
        log: Option<&mut Log>,
    ) -> Result<Option<Entry>, AgentError> {
        let bytes = cp
            .map(|c| log::encode_event("checkpoint", checkpoint_value(c)))
            .transpose()?;
        let after = cp.map(|cp| Entry {
            id: id.clone(),
            generation: old.map_or(0, |e| e.generation),
            revision: cp.logical_revision(),
            title: old.and_then(|e| e.title.clone()),
            project: old.map_or_else(
                || self.project.clone().unwrap_or_default(),
                |e| e.project.clone(),
            ),
        });
        self.publish_change(id, old, after, bytes.as_deref(), log, None)
    }

    pub(super) fn publish_change(
        &self,
        id: &SessionId,
        old: Option<&Entry>,
        mut after: Option<Entry>,
        bytes: Option<&[u8]>,
        mut log: Option<&mut Log>,
        rewrite: Option<&super::log::rewrite::Plan<'_>>,
    ) -> Result<Option<Entry>, AgentError> {
        let dir = self.directory(id);
        let path = dir.join(EVENTS);
        let staged = dir.join(STAGED);
        loop {
            let current = self.index()?;
            let epoch = current.epoch;
            let target = epoch.checked_add(1).ok_or_else(invalid)?;
            if (old.is_none() || rewrite.is_some())
                && let Some(entry) = &mut after
            {
                entry.generation = target;
            }
            if after.as_ref().is_some_and(|entry| entry.project.is_empty()) {
                return Err(store_error("a project is required to create a session"));
            }
            remove_if_present(&staged)?;
            current.stage(&staged, id, old, after.as_ref())?;
            if let Some(plan) = rewrite {
                let temp = dir.join(INITIAL);
                remove_if_present(&temp)?;
                plan.stage(&temp, after.as_ref().ok_or_else(invalid)?)?;
            } else if old.is_none() {
                if host::present(&path)? {
                    return Err(invalid());
                }
                let body = log::initial(
                    after.as_ref().ok_or_else(invalid)?,
                    bytes.ok_or_else(invalid)?,
                )?;
                host::publish_bytes(&dir.join(INITIAL), &body)?;
            }
            host::sync_parent(&dir)?;
            let _lock = self.index_lock()?;
            if self.current()?.epoch != epoch {
                continue;
            }
            if let Some(plan) = rewrite {
                plan.check_original(&path)?;
            }
            let mut pending = json!({
                "epoch": epoch,
                "offset": log.as_ref().map_or(0, |l| l.end),
            });
            pending["before"] = old.map_or(Value::Null, Entry::value);
            pending["after"] = after.as_ref().map_or(Value::Null, Entry::value);
            host::publish_bytes(
                &self.root.join(PENDING),
                &serde_json::to_vec(&pending).map_err(|_| invalid())?,
            )?;
            if let Some(log) = log.as_deref_mut() {
                log.append(bytes.ok_or_else(invalid)?)?;
            } else if after.is_some() {
                host::publish_stage(&dir.join(INITIAL), &path)?;
            } else {
                host::remove_existing(&path)?;
            }
            host::sync_parent(&dir)?;
            self.publish_index(&dir, old.is_none() || after.is_none())?;
            self.clear_pending()?;
            return Ok(after);
        }
    }
}

impl AppendOnlySessionStore {
    /// Lists saved metadata without opening any session body.
    pub(super) fn read_page(
        &self,
        cursor: Option<&SessionCursor>,
        limit: usize,
    ) -> Result<SessionPage, AgentError> {
        let mut index = self.index()?;
        if let Some(cursor) = cursor {
            if cursor.epoch != index.epoch || cursor.project.as_deref() != self.cursor_scope() {
                return Err(store_error("session listing changed; refresh the cursor"));
            }
            index
                .input
                .seek(SeekFrom::Start(cursor.offset))
                .map_err(io_error)?;
            index.previous = Some(cursor.after.clone());
            index
                .bindings
                .seek(SeekFrom::Start(cursor.binding_offset))
                .map_err(io_error)?;
        }
        let mut sessions = Vec::new();
        let mut projects = Vec::new();
        let mut titles = HashMap::new();
        let mut scanned = 0;
        let mut next = None;
        while let Some(entry) = index.next()? {
            if limit == 0 {
                break;
            }
            scanned += 1;
            if self.accepts(&entry) {
                if let Some(title) = entry.title {
                    titles.insert(entry.id.clone(), title);
                }
                projects.push(entry.project);
                sessions.push(SessionMetadata {
                    session: entry.id.clone(),
                    logical_revision: entry.revision,
                });
            }
            if sessions.len() == limit || scanned == SOURCE_PAGE_SIZE {
                let offset = index.input.stream_position().map_err(io_error)?;
                let binding_offset = index.bindings.stream_position().map_err(io_error)?;
                if index.next()?.is_some() {
                    next = Some(SessionCursor {
                        epoch: index.epoch,
                        after: entry.id,
                        offset,
                        binding_offset,
                        project: self.cursor_scope().map(str::to_owned),
                    });
                }
                break;
            }
        }
        Ok(SessionPage {
            sessions,
            projects,
            titles,
            next,
        })
    }
}
