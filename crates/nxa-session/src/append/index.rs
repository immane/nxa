use super::*;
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
    pub(super) fn value(&self) -> Value {
        json!({"session":self.id.as_str(),"generation":self.generation,"logical_revision":self.revision,"project":self.project,"title":self.title})
    }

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
        Ok(Self {
            id: SessionId::new(string(field(value, "session")?)?).map_err(|_| invalid())?,
            generation: number(field(value, "generation")?)?,
            revision: number(field(value, "logical_revision")?)?,
            project: project_id(string(field(value, "project")?)?)?,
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
    input: BufReader<File>,
    bindings: BufReader<File>,
    pub epoch: u64,
    previous: Option<SessionId>,
}

fn header(epoch: u64) -> String {
    format!("[{{\"revision\":{REVISION},\"epoch\":{epoch}}}\n")
}

fn line(input: &mut BufReader<File>) -> Result<Vec<u8>, AgentError> {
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
    fn open_header(root: &Path) -> Result<(BufReader<File>, u64), AgentError> {
        let mut input = BufReader::new(existing(&root.join(INDEX), false)?);
        let first = line(&mut input)?;
        let header = document(first.strip_prefix(b"[").ok_or_else(invalid)?)?;
        check_keys(&header, &["revision", "epoch"])?;
        if number(field(&header, "revision")?)? != REVISION {
            return Err(invalid());
        }
        Ok((input, number(field(&header, "epoch")?)?))
    }

    pub fn open(root: &Path) -> Result<Self, AgentError> {
        let (input, epoch) = Self::open_header(root)?;
        let mut bindings = BufReader::new(existing(&root.join(BINDINGS), false)?);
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
        let mut data = document(row.strip_prefix(b",").ok_or_else(invalid)?)?;
        check_keys(
            &data,
            &["session", "generation", "logical_revision", "title"],
        )?;
        let id = string(field(&data, "session")?)?;
        let pair = if self.previous.is_some() {
            binding.strip_prefix(b",").ok_or_else(invalid)?
        } else {
            &binding
        };
        let map = document(&[b"{", pair, b"}"].concat())?;
        check_keys(&map, &[&id])?;
        data["project"] = field(&map, &id)?.clone();
        let entry = Entry::parse(&data)?;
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

    pub fn find(mut self, id: &SessionId) -> Result<Option<Entry>, AgentError> {
        while let Some(row) = self.next()? {
            match row.id.as_str().cmp(id.as_str()) {
                std::cmp::Ordering::Less => continue,
                std::cmp::Ordering::Equal => return Ok(Some(row)),
                std::cmp::Ordering::Greater => break,
            }
        }
        Ok(None)
    }

    fn stage(
        mut self,
        path: &Path,
        id: &SessionId,
        old: Option<&Entry>,
        new: Option<&Entry>,
    ) -> Result<(), AgentError> {
        let mut output = std::io::BufWriter::new(create_private(path).map_err(io_error)?);
        let mut bindings = if old.is_none() || new.is_none() {
            let path = path.with_file_name(PROJECTS_NEW);
            remove(&path)?;
            let mut file = std::io::BufWriter::new(create_private(&path).map_err(io_error)?);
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
        let mut separator = "";
        let mut emit = |row: &Entry| {
            if let Some(file) = bindings.as_mut() {
                writeln!(
                    file,
                    "{separator}{}:{}",
                    json!(row.id.as_str()),
                    json!(row.project)
                )
                .map_err(io_error)?;
                separator = ",";
            }
            let mut value = row.value();
            value.as_object_mut().ok_or_else(invalid)?.remove("project");
            writeln!(output, ",{value}").map_err(io_error)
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
        output
            .write_all(b"]\n")
            .and_then(|_| output.flush())
            .map_err(io_error)?;
        if let Some(mut file) = bindings {
            file.write_all(b"}\n")
                .and_then(|_| file.flush())
                .and_then(|_| file.get_ref().sync_all())
                .map_err(io_error)?;
        }
        output.get_ref().sync_all().map_err(io_error)
    }
}

pub(super) const INDEX: &str = "session-index.json";
const PENDING: &str = "session-pending.json";
const STAGED: &str = "index.new";
pub(super) const BINDINGS: &str = "session-projects.json";
const PROJECTS_NEW: &str = "projects.new";
const INITIAL: &str = "events.new";

fn remove(path: &Path) -> Result<(), AgentError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(e)),
    }
}

impl AppendOnlySessionStore {
    pub(super) fn initialize(&self) -> Result<(), AgentError> {
        let _lock = self.index_lock()?;
        let index = self.root.join(INDEX);
        if !index.try_exists().map_err(io_error)? {
            for item in fs::read_dir(&self.root).map_err(io_error)? {
                let item = item.map_err(io_error)?;
                if !matches!(
                    item.file_name().to_str(),
                    Some("index.lock" | "session-store.lock" | "session-projects.json")
                ) {
                    return Err(store_error(
                        "session directory is not empty; explicit migration required",
                    ));
                }
            }
            let bindings = self.root.join(BINDINGS);
            if bindings.try_exists().map_err(io_error)? {
                if read_snapshot(&bindings)?.as_deref() != Some(b"{\n}\n") {
                    return Err(invalid());
                }
            } else {
                atomic_write(&bindings, b"{\n}\n", &mut false, sync_directory)?;
            }
            atomic_write(
                &index,
                format!("{}]\n", header(0)).as_bytes(),
                &mut false,
                sync_directory,
            )?;
        }
        Index::open_header(&self.root)?;
        prepare_directory(&self.root.join("sessions"))?;
        prepare_directory(&self.root.join("locks"))?;
        sync_directory(&self.root)?;
        let Some(bytes) = self.pending()? else {
            Index::open(&self.root)?;
            return Ok(());
        };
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
        let (_, current_epoch) = Index::open_header(&self.root)?;
        if current_epoch == epoch.checked_add(1).ok_or_else(invalid)?
            && (before.is_none() || after.is_none())
        {
            check_directory(&self.directory(id))?;
            self.publish_bindings(&self.directory(id))?;
        }
        let current = Index::open(&self.root)?;
        let published = current.epoch == epoch.checked_add(1).ok_or_else(invalid)?;
        if (!published && current.epoch != epoch)
            || current.find(id)?.as_ref()
                != if published {
                    after.as_ref()
                } else {
                    before.as_ref()
                }
        {
            return Err(invalid());
        }
        let dir = self.directory(id);
        check_directory(&dir)?;
        let path = dir.join(EVENTS);
        if !published {
            // Validate the entire original index before touching any body.
            let staged = dir.join(STAGED);
            remove(&staged)?;
            Index::open(&self.root)?.stage(&staged, id, before.as_ref(), after.as_ref())?;
        }
        match (&before, &after) {
            (None, Some(entry)) if entry.generation == epoch + 1 && offset == 0 => {
                let stage = dir.join(INITIAL);
                if !path.try_exists().map_err(io_error)? {
                    if published {
                        return Err(invalid());
                    }
                    Log::open(existing(&stage, false)?, entry.clone(), false)?;
                    fs::rename(stage, &path).map_err(io_error)?;
                }
                Log::open(existing(&path, false)?, entry.clone(), false)?;
            }
            (Some(old), Some(new))
                if old.id == new.id
                    && old.project == new.project
                    && new.generation == epoch + 1
                    && old.generation <= epoch
                    && new.revision > old.revision
                    && offset == 0 =>
            {
                let stage = dir.join(INITIAL);
                if stage.try_exists().map_err(io_error)? {
                    if published {
                        return Err(invalid());
                    }
                    let original = Log::open(existing(&path, false)?, old.clone(), false)?;
                    let replacement = Log::open(existing(&stage, false)?, new.clone(), false)?;
                    original.verify_evidence(&replacement)?;
                    fs::rename(stage, &path).map_err(io_error)?;
                }
                Log::open(existing(&path, false)?, new.clone(), false)?;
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
                if !log::recover_append(&path, old, new, offset)? {
                    if published {
                        return Err(invalid());
                    }
                    remove(&dir.join(STAGED))?;
                    return self.clear_pending();
                }
            }
            (Some(old), None) if offset == 0 => {
                if path.try_exists().map_err(io_error)? {
                    Log::open(existing(&path, false)?, old.clone(), false)?;
                    remove(&path)?;
                }
            }
            _ => return Err(invalid()),
        }
        sync_directory(&dir)?;
        if !published {
            self.publish_index(&dir, before.is_none() || after.is_none())?;
        }
        self.clear_pending()
    }

    fn pending(&self) -> Result<Option<Vec<u8>>, AgentError> {
        let Some(file) = open_operations(&self.root.join(PENDING), false, false)? else {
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
        remove(&self.root.join(PENDING))?;
        sync_directory(&self.root)
    }

    fn publish_bindings(&self, dir: &Path) -> Result<(), AgentError> {
        let path = dir.join(PROJECTS_NEW);
        if path.try_exists().map_err(io_error)? {
            existing(&path, false)?;
            fs::rename(path, self.root.join(BINDINGS)).map_err(io_error)?;
            sync_directory(&self.root)?;
            sync_directory(dir)?;
        }
        Ok(())
    }

    fn publish_index(&self, dir: &Path, bindings: bool) -> Result<(), AgentError> {
        sync_directory(dir)?;
        fs::rename(dir.join(STAGED), self.root.join(INDEX)).map_err(io_error)?;
        sync_directory(&self.root)?;
        if bindings {
            existing(&dir.join(PROJECTS_NEW), false)?;
            self.publish_bindings(dir)?;
        }
        sync_directory(dir)
    }

    pub(super) fn index(&self) -> Result<Index, AgentError> {
        self.check_scope()?;
        let _lock = self.index_lock()?;
        self.current()
    }

    fn current(&self) -> Result<Index, AgentError> {
        if open_operations(&self.root.join(PENDING), false, false)?.is_some() {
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
            remove(&staged)?;
            current.stage(&staged, id, old, after.as_ref())?;
            if let Some(plan) = rewrite {
                let temp = dir.join(INITIAL);
                remove(&temp)?;
                plan.stage(&temp, after.as_ref().ok_or_else(invalid)?)?;
            } else if old.is_none() {
                if path.try_exists().map_err(io_error)? {
                    return Err(invalid());
                }
                let body = log::initial(
                    after.as_ref().ok_or_else(invalid)?,
                    bytes.ok_or_else(invalid)?,
                )?;
                atomic_write(&dir.join(INITIAL), &body, &mut false, sync_directory)?;
            }
            sync_directory(&dir)?;
            let _lock = self.index_lock()?;
            if self.current()?.epoch != epoch {
                continue;
            }
            if let Some(plan) = rewrite {
                plan.check_original(&path)?;
            }
            let pending = json!({
                "epoch": epoch,
                "before": old.map(Entry::value),
                "after": after.as_ref().map(Entry::value),
                "offset": log.as_ref().map_or(0, |l| l.end),
            });
            atomic_write(
                &self.root.join(PENDING),
                pending.to_string().as_bytes(),
                &mut false,
                sync_directory,
            )?;
            if let Some(log) = log.as_deref_mut() {
                log.append(bytes.ok_or_else(invalid)?)?;
            } else if after.is_some() {
                fs::rename(dir.join(INITIAL), &path).map_err(io_error)?;
            } else {
                fs::remove_file(&path).map_err(io_error)?;
            }
            sync_directory(&dir)?;
            self.publish_index(&dir, old.is_none() || after.is_none())?;
            self.clear_pending()?;
            return Ok(after);
        }
    }

    /// Lists saved metadata without opening any session body.
    pub(super) fn read_page(
        &self,
        cursor: Option<&SessionCursor>,
        limit: usize,
    ) -> Result<SessionPage, AgentError> {
        let mut index = self.index()?;
        if let Some(cursor) = cursor {
            if cursor.epoch != index.epoch || cursor.project != self.project {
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
                        project: self.project.clone(),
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
