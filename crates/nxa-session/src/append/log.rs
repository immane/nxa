use super::*;

pub(super) mod rewrite;

fn next(input: &mut impl BufRead, buf: &mut Vec<u8>) -> Result<Option<Value>, AgentError> {
    buf.clear();
    input
        .take(MAX_STORE_BYTES as u64 + 1)
        .read_until(b'\n', buf)
        .map_err(io_error)?;
    if buf.len() > MAX_STORE_BYTES {
        return Err(capacity_error(
            "session log record exceeds the document limit",
        ));
    }
    if !buf.ends_with(b"\n") {
        return Ok(None);
    }
    document(buf).map(Some)
}

fn event(value: &Value) -> Result<(&str, &Value), AgentError> {
    check_keys(value, &["kind", "record"])?;
    Ok((
        field(value, "kind")?.as_str().ok_or_else(invalid)?,
        field(value, "record")?,
    ))
}

fn encode_line(value: &Value) -> Result<Vec<u8>, AgentError> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| invalid())?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(super) fn encode_event(kind: &str, record: Value) -> Result<Vec<u8>, AgentError> {
    let mut event = json!({"kind":kind});
    event["record"] = record;
    let bytes = encode_line(&event)?;
    document(&bytes)?;
    Ok(bytes)
}

pub(super) fn initial(entry: &Entry, checkpoint: &[u8]) -> Result<Vec<u8>, AgentError> {
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid())?
        .as_secs();
    let mut bytes = encode_line(&json!({
        "format":"nxa-session", "revision":REVISION, "session":entry.id.as_str(),
        "generation":entry.generation, "created_at":created
    }))?;
    bytes.extend_from_slice(checkpoint);
    Ok(bytes)
}

#[derive(Clone, Copy)]
struct Span {
    first: u64,
    offset: u64,
}

type Key = (RunId, CallId);

#[derive(Default, Clone, Copy)]
struct Operation {
    intent: Option<u64>,
    outcome: Option<u64>,
}

enum Change {
    Duplicate,
    Checkpoint(SessionCheckpoint),
    Sources(u64, RunId, Option<String>),
    Operation(Key, Operation),
}

// Bound resident lookup state independently of retained records. Misses
// after saturation use the authoritative prefix, never guessed absence.
const CACHE_ENTRIES: usize = 65_536;

pub(super) struct Log<F = host::DataFile> {
    file: F,
    pub entry: Entry,
    pub end: u64,
    pub last: u64,
    pub checkpoint: SessionCheckpoint,
    spans: Vec<Span>,
    stride: u64,
    operations: HashMap<Key, Operation>,
    latest_run: Option<RunId>,
    stamp: host::Stamp,
    #[cfg(any(unix, windows))]
    pub uncertain: bool,
    #[cfg(any(unix, windows))]
    pub warning: bool,
    #[cfg(any(unix, windows))]
    pub threshold: u64,
}

// Detached logs retain bounded fold state but cannot perform I/O. An NTFS
// reader must never survive its session lease, even in the idle cache.
#[cfg(windows)]
impl<F> Log<F> {
    pub(super) fn with_file<T>(self, file: T) -> Log<T> {
        Log {
            file,
            entry: self.entry,
            end: self.end,
            last: self.last,
            checkpoint: self.checkpoint,
            spans: self.spans,
            stride: self.stride,
            operations: self.operations,
            latest_run: self.latest_run,
            stamp: self.stamp,
            uncertain: self.uncertain,
            warning: self.warning,
            threshold: self.threshold,
        }
    }
}

#[cfg(windows)]
impl Log<()> {
    pub(super) fn reusable(&self, entry: &Entry, stamp: &host::Stamp) -> bool {
        self.entry == *entry && same_file(&self.stamp, stamp)
    }
}

#[cfg(windows)]
#[derive(Debug)]
pub(super) enum EventKind {
    Duplicate,
    Body,
    Title(String),
    Checkpoint,
}

#[cfg(windows)]
pub(super) struct ValidatedEvent {
    change: Change,
    len: u64,
    kind: EventKind,
}

#[cfg(windows)]
impl ValidatedEvent {
    pub(super) fn is_duplicate(&self) -> bool {
        matches!(self.kind, EventKind::Duplicate)
    }

    pub(super) fn after_entry(&self, old: &Entry) -> Option<Entry> {
        match &self.kind {
            EventKind::Title(title) => {
                let mut entry = old.clone();
                entry.title = Some(title.clone());
                Some(entry)
            }
            EventKind::Checkpoint => {
                let Change::Checkpoint(checkpoint) = &self.change else {
                    return None;
                };
                let mut entry = old.clone();
                entry.revision = checkpoint.logical_revision();
                Some(entry)
            }
            _ => None,
        }
    }
}

#[cfg(windows)]
pub(super) fn inspect_append(
    file: host::DataFile,
    old: &Entry,
    new: &Entry,
    offset: u64,
) -> Result<(bool, Log<()>), AgentError> {
    let stamp = private(&file)?;
    let len = stamp.len();
    if offset == 0 || offset > len {
        return Err(invalid());
    }
    let mut input = reader(&file, offset);
    let mut buf = Vec::new();
    let complete = if let Some(value) = next(&mut input, &mut buf)? {
        let expected = if old.revision == new.revision {
            "source_batch"
        } else {
            "checkpoint"
        };
        if event(&value)?.0 != expected || offset + buf.len() as u64 != len {
            return Err(invalid());
        }
        true
    } else {
        false
    };
    let entry = if complete { new } else { old };
    let log = Log::fold(file, entry.clone())?;
    if !complete && log.end != offset {
        return Err(invalid());
    }
    Ok((complete, log.with_file(())))
}

#[cfg(windows)]
impl Log {
    pub(super) fn validate_event(&self, bytes: &[u8]) -> Result<ValidatedEvent, AgentError> {
        let line = bytes.strip_suffix(b"\n").ok_or_else(invalid)?;
        if bytes.len() > MAX_STORE_BYTES {
            return Err(capacity_error(
                "session log record exceeds the document limit",
            ));
        }
        if line.contains(&b'\n') {
            return Err(invalid());
        }
        let change = self.validate(&document(bytes)?)?;
        let kind = match &change {
            Change::Duplicate => EventKind::Duplicate,
            Change::Checkpoint(_) => EventKind::Checkpoint,
            Change::Sources(_, _, Some(title)) => EventKind::Title(title.clone()),
            Change::Sources(_, _, None) | Change::Operation(..) => EventKind::Body,
        };
        Ok(ValidatedEvent {
            change,
            len: bytes.len() as u64,
            kind,
        })
    }
}

#[cfg(unix)]
pub(super) fn recover_append(
    path: &host::Location,
    old: &Entry,
    new: &Entry,
    offset: u64,
    published: bool,
) -> Result<bool, AgentError> {
    let file = existing(path, true)?;
    if offset == 0 || offset > private(&file)?.len() {
        return Err(invalid());
    }
    let mut input = reader(&file, offset);
    let mut buf = Vec::new();
    let complete = if let Some(value) = next(&mut input, &mut buf)? {
        let expected = if old.revision == new.revision {
            "source_batch"
        } else {
            "checkpoint"
        };
        // The fold checks the resulting revision and title against the new row.
        if event(&value)?.0 != expected || offset + buf.len() as u64 != private(&file)?.len() {
            return Err(invalid());
        }
        true
    } else {
        false
    };
    if published && !complete {
        // The index already acknowledges this record. Preserve a torn tail
        // as evidence instead of rolling back a committed append.
        return Err(invalid());
    }
    let entry = if complete { new } else { old };
    let log = Log::fold(file, entry.clone())?;
    if !complete && log.end != offset {
        return Err(invalid());
    }
    host::reconcile(&log.file, log.end, !complete)?;
    Ok(complete)
}

#[cfg(windows)]
impl<F> Log<F> {
    pub(super) fn body_version(&self) -> [u8; 48] {
        self.stamp.version_material()
    }

    pub(super) fn commit_event(&mut self, event: ValidatedEvent) {
        if !matches!(event.kind, EventKind::Duplicate) {
            self.apply(event.change, event.len);
        }
    }

    pub(super) fn set_stamp(&mut self, stamp: host::Stamp) {
        self.stamp = stamp;
    }
}

impl<F> Log<F> {
    fn apply(&mut self, change: Change, len: u64) {
        match change {
            Change::Duplicate => {}
            Change::Checkpoint(cp) => self.checkpoint = cp,
            Change::Operation(key, op) => {
                if self.operations.len() < CACHE_ENTRIES || self.operations.contains_key(&key) {
                    self.operations.insert(key, op);
                }
            }
            Change::Sources(last, run, title) => {
                if title.is_some() {
                    self.entry.title = title;
                }
                self.latest_run = Some(run);
                let first = self.last + 1;
                if self.spans.last().is_none_or(|s| {
                    first - s.first >= 256 * self.stride
                        || self.end - s.offset >= 1_048_576 * self.stride
                }) {
                    if self.spans.len() == CACHE_ENTRIES {
                        // Double the stride in place, retaining capacity for later appends.
                        for i in 0..CACHE_ENTRIES / 2 {
                            self.spans[i] = self.spans[2 * i];
                        }
                        self.spans.truncate(CACHE_ENTRIES / 2);
                        self.stride *= 2;
                    }
                    self.spans.push(Span {
                        first,
                        offset: self.end,
                    });
                }
                self.last = last;
            }
        }
        self.end += len;
    }

    pub fn encode_items(
        &self,
        run: &RunId,
        items: &[ModelContextItem],
    ) -> Result<Vec<u8>, AgentError> {
        let mut bytes = br#"{"kind":"source_batch","record":["#.to_vec();
        let mut seq = self.last;
        for item in items {
            seq = seq.checked_add(1).ok_or_else(invalid)?;
            if seq != self.last + 1 {
                bytes.push(b',');
            }
            let record = SourceRecord::new(self.entry.id.clone(), seq, run.clone(), item.clone())?;
            serde_json::to_writer(&mut bytes, &source_record_value(&record))
                .map_err(|_| invalid())?;
            if bytes.len() + 3 > MAX_STORE_BYTES {
                return Err(capacity_error("session batch exceeds the document limit"));
            }
        }
        bytes.extend_from_slice(b"]}\n");
        Ok(bytes)
    }
}

impl Log {
    #[cfg(test)]
    pub(super) fn validate_unindexed_append(&self, bytes: &[u8]) -> Result<bool, AgentError> {
        let line = bytes.strip_suffix(b"\n").ok_or_else(invalid)?;
        if bytes.len() > MAX_STORE_BYTES || line.contains(&b'\n') {
            return Err(invalid());
        }
        match self.validate(&document(bytes)?)? {
            Change::Duplicate => Ok(false),
            Change::Sources(_, _, None) | Change::Operation(..) => Ok(true),
            // Checkpoints and first titles require a metadata transaction.
            Change::Checkpoint(_) | Change::Sources(_, _, Some(_)) => Err(invalid()),
        }
    }

    #[cfg(all(test, unix))]
    pub fn spans_count(&self) -> usize {
        self.spans.len()
    }
    pub fn matches(&self, meta: &host::Stamp) -> bool {
        same_file(&self.stamp, meta)
    }

    #[cfg(unix)]
    pub fn open_writer(file: host::DataFile, entry: Entry) -> Result<Self, AgentError> {
        let mut log = Self::fold(file, entry)?;
        host::reconcile(&log.file, log.end, log.end != log.stamp.len())?;
        log.stamp = private(&log.file)?;
        Ok(log)
    }

    pub(super) fn fold(file: host::DataFile, entry: Entry) -> Result<Self, AgentError> {
        let meta = private(&file)?;
        let len = meta.len();
        let mut input = reader(&file, 0);
        let mut buf = Vec::new();
        let header = next(&mut input, &mut buf)?.ok_or_else(invalid)?;
        check_keys(
            &header,
            &["format", "revision", "session", "generation", "created_at"],
        )?;
        number(field(&header, "created_at")?)?;
        if field(&header, "format")? != "nxa-session"
            || number(field(&header, "revision")?)? != REVISION
            || field(&header, "session")? != entry.id.as_str()
            || number(field(&header, "generation")?)? != entry.generation
        {
            return Err(invalid());
        }
        let header_len = buf.len() as u64;
        let first = next(&mut input, &mut buf)?.ok_or_else(invalid)?;
        let ("checkpoint", record) = event(&first)? else {
            return Err(invalid());
        };
        let checkpoint = parse_checkpoint(record)?;
        if checkpoint.session() != &entry.id {
            return Err(invalid());
        }
        let end = header_len + buf.len() as u64;
        // Keep the header reader's buffered bytes for the rest of the fold.
        // Retry lookups use a separate positioned cursor on the same object.
        let mut log = Self {
            file: file.try_clone().map_err(io_error)?,
            entry,
            end,
            checkpoint,
            last: 0,
            spans: Vec::new(),
            stride: 1,
            operations: HashMap::new(),
            latest_run: None,
            stamp: meta,
            #[cfg(any(unix, windows))]
            uncertain: false,
            #[cfg(any(unix, windows))]
            warning: false,
            #[cfg(any(unix, windows))]
            threshold: WARNING_BYTES,
        };
        let indexed_title = log.entry.title.take();
        while let Some(value) = next(&mut input, &mut buf)? {
            let change = log.validate(&value)?;
            log.apply(change, buf.len() as u64);
        }
        if log.end + buf.len() as u64 != len
            || log.entry.revision != log.checkpoint.logical_revision()
            || log.entry.title != indexed_title
            || !log.matches(&private(&log.file)?)
        {
            return Err(invalid());
        }
        Ok(log)
    }

    fn lookup(&self, key: &Key) -> Result<Operation, AgentError> {
        if let Some(op) = self.operations.get(key) {
            return Ok(*op);
        }
        let mut op = Operation::default();
        if self.operations.len() < CACHE_ENTRIES {
            return Ok(op);
        }
        let mut input = reader(&self.file, 0);
        let mut buf = Vec::new();
        next(&mut input, &mut buf)?.ok_or_else(invalid)?;
        let mut offset = buf.len() as u64;
        while offset < self.end {
            let value = next(&mut input, &mut buf)?.ok_or_else(invalid)?;
            let (kind, record) = event(&value)?;
            if matches!(kind, "intent" | "outcome")
                && field(record, "run")? == key.0.as_str()
                && field(record, "call")? == key.1.as_str()
            {
                if kind == "intent" {
                    op.intent = Some(offset)
                } else {
                    op.outcome = Some(offset)
                }
            }
            offset += buf.len() as u64;
        }
        Ok(op)
    }

    fn validate(&self, value: &Value) -> Result<Change, AgentError> {
        let (kind, record) = event(value)?;
        match kind {
            "checkpoint" => {
                let checkpoint = parse_checkpoint(record)?;
                if checkpoint == self.checkpoint {
                    return Ok(Change::Duplicate);
                }
                if checkpoint.session() != &self.entry.id
                    || checkpoint.logical_revision() <= self.checkpoint.logical_revision()
                {
                    return Err(store_error("stale or conflicting session checkpoint"));
                }
                Ok(Change::Checkpoint(checkpoint))
            }
            "source_batch" => {
                let records = record
                    .as_array()
                    .filter(|batch| !batch.is_empty())
                    .ok_or_else(invalid)?;
                let mut last = self.last;
                let mut title = None;
                let mut previous = None;
                for value in records {
                    let source = parse_source_record(value)?;
                    let seq = source.sequence();
                    if source.session() != &self.entry.id
                        || matches!(source.item(), ModelContextItem::AssistantCall{call,..} if call.run()!=source.run())
                        || previous.is_some_and(|prev| Some(prev) != seq.checked_sub(1))
                    {
                        return Err(invalid());
                    }
                    previous = Some(seq);
                    if seq <= self.last {
                        if self.page(seq - 1, 1)?.first() != Some(&source) {
                            return Err(store_error("conflicting source sequence"));
                        }
                    } else if last.checked_add(1) == Some(seq) {
                        if self.entry.title.is_none() && title.is_none() {
                            title = source.prompt_title();
                        }
                        last = seq;
                    } else {
                        return Err(store_error("source sequence gap"));
                    }
                }
                let run = RunId::new(string(field(records.last().ok_or_else(invalid)?, "run")?)?)
                    .map_err(|_| invalid())?;
                Ok(if last == self.last {
                    Change::Duplicate
                } else {
                    Change::Sources(last, run, title)
                })
            }
            "intent" | "outcome" => {
                let mut not_started = false;
                let key = if kind == "intent" {
                    let intent = parse_intent(record)?;
                    (intent.run, intent.call)
                } else {
                    let outcome = parse_outcome(record)?;
                    not_started = pre_dispatch(&outcome);
                    (outcome.run, outcome.call)
                };
                let mut op = self.lookup(&key)?;
                // A denial can be recorded before dispatch, without an intent.
                // Never accept a later intent for a call already refused.
                if kind == "intent" && op.intent.is_none() && op.outcome.is_some() {
                    return Err(invalid());
                }
                let slot = if kind == "intent" {
                    &mut op.intent
                } else {
                    if op.intent.is_none() && !not_started {
                        return Err(store_error("tool outcome has no intent in this session"));
                    }
                    &mut op.outcome
                };
                if let Some(offset) = *slot {
                    let old = next(&mut reader(&self.file, offset), &mut Vec::new())?
                        .ok_or_else(invalid)?;
                    if old != *value {
                        return Err(store_error("conflicting session operation"));
                    }
                    return Ok(Change::Duplicate);
                }
                // A new intent belongs to a run with a durable source here.
                // The active run is normally the last one appended.
                if (kind == "intent" || not_started) && self.latest_run.as_ref() != Some(&key.0) {
                    let mut cursor = 0;
                    loop {
                        let page = self.page(cursor, SOURCE_PAGE_SIZE)?;
                        if page.iter().any(|source| source.run() == &key.0) {
                            break;
                        }
                        cursor = page
                            .last()
                            .ok_or_else(|| {
                                store_error("tool intent has no owning run in this session")
                            })?
                            .sequence();
                    }
                }
                *slot = Some(self.end);
                Ok(Change::Operation(key, op))
            }
            _ => Err(invalid()),
        }
    }

    pub fn page(&self, after: u64, limit: usize) -> Result<Vec<SourceRecord>, AgentError> {
        if limit == 0 || after >= self.last {
            return Ok(Vec::new());
        }
        let i = self.spans.partition_point(|s| s.first <= after + 1);
        let start = self.spans[i - 1].offset;
        let mut input = reader(&self.file, start);
        let mut buf = Vec::new();
        let mut page = Vec::new();
        let mut cursor = after;
        let mut bytes = 0usize;
        while cursor < self.last && page.len() < limit.min(SOURCE_PAGE_SIZE) {
            let value = next(&mut input, &mut buf)?.ok_or_else(invalid)?;
            let ("source_batch", records) = event(&value)? else {
                continue;
            };
            for value in records.as_array().ok_or_else(invalid)? {
                let seq = number(field(value, "sequence")?)?;
                if seq <= cursor {
                    continue;
                }
                let source = parse_source_record(value)?;
                if seq != cursor + 1 || source.session() != &self.entry.id {
                    return Err(invalid());
                }
                bytes = bytes.saturating_add(source.item().payload_bytes());
                if bytes > MAX_STORE_BYTES && !page.is_empty() {
                    return Ok(page);
                }
                page.push(source);
                cursor = seq;
                if page.len() == limit.min(SOURCE_PAGE_SIZE) {
                    break;
                }
            }
        }
        Ok(page)
    }

    pub fn window(
        &self,
        max_items: usize,
        max_bytes: usize,
    ) -> Result<(Vec<SourceRecord>, usize), AgentError> {
        let mut end = self.last;
        let mut suffix = Vec::new();
        let mut bytes = 0usize;
        'pages: while end > 0 && suffix.len() < max_items {
            let count = (max_items - suffix.len()).min(SOURCE_PAGE_SIZE) as u64;
            let start = end.saturating_sub(count);
            // A page may stop on its byte budget. Narrow from the right
            // until the returned range actually reaches the desired end.
            let mut after = start;
            let page = loop {
                let page = self.page(after, (end - after) as usize)?;
                let last = page.last().ok_or_else(invalid)?.sequence();
                if last == end {
                    break page;
                }
                if last <= after || last > end {
                    return Err(invalid());
                }
                after = last;
            };
            for source in page.into_iter().rev() {
                bytes = bytes.saturating_add(source.item().payload_bytes());
                if bytes > max_bytes {
                    break 'pages;
                }
                suffix.push(source);
            }
            end = after;
        }
        if suffix.len() as u64 == self.last
            && suffix.last().is_some_and(|s| !s.item().starts_exchange())
        {
            return Err(invalid());
        }
        while suffix.last().is_some_and(|s| !s.item().starts_exchange()) {
            suffix.pop();
        }
        if self.last != 0 && suffix.is_empty() {
            return Err(capacity_error(
                "latest session exchange exceeds restore bounds",
            ));
        }
        let omitted = usize::try_from(self.last - suffix.len() as u64).map_err(|_| invalid())?;
        suffix.reverse();
        Ok((suffix, omitted))
    }
}

#[cfg(unix)]
impl Log {
    pub(super) fn new_title(&self, bytes: &[u8]) -> Result<Option<String>, AgentError> {
        if self.entry.title.is_none()
            && let Change::Sources(_, _, title) = self.validate(&document(bytes)?)?
        {
            return Ok(title);
        }
        Ok(None)
    }

    pub fn append(&mut self, bytes: &[u8]) -> Result<(), AgentError> {
        let change = self.validate(&document(bytes)?)?;
        if matches!(change, Change::Duplicate) {
            return Ok(());
        }
        self.uncertain = true;
        host::append(&mut self.file, self.end, bytes)?;
        let old = self.end;
        self.apply(change, bytes.len() as u64);
        self.stamp = private(&self.file)?;
        if self.stamp.len() != self.end {
            return Err(invalid());
        }
        self.warning |= old < self.threshold && self.end >= self.threshold;
        self.uncertain = false;
        Ok(())
    }
}
