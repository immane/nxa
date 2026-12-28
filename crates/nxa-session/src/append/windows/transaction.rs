//! Windows revision-6 metadata/body transactions and crash recovery.
//!
//! Every replacement or removal is a same-directory handle-relative move to
//! an unoccupied transaction name followed by a verified directory flush.
//! The pending marker is durable before the first visible mutation. Recovery
//! classifies existing artifacts only by validated content, never timestamps.

use super::*;
use nxa_windows::ntfs::{FileStamp, PrivateDirectory};
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};

use nxa_windows::ntfs::PrivateStream;

pub(super) const BODY: &str = EVENTS;
pub(super) const INDEX_BACKUP: &str = "session-index.old";
pub(super) const PROJECTS_BACKUP: &str = "session-projects.old";
pub(super) const BODY_BACKUP: &str = "events.old";
const PENDING_LIMIT: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pending {
    pub epoch: u64,
    pub offset: u64,
    pub before: Option<Entry>,
    pub after: Option<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TxKind {
    Create,
    Delete,
    Rewrite,
    Append,
}

impl Pending {
    pub fn parse(bytes: &[u8]) -> Result<Self, AgentError> {
        let data = document(bytes)?;
        check_keys(&data, &["epoch", "before", "after", "offset"])?;
        let epoch = number(field(&data, "epoch")?)?;
        let offset = number(field(&data, "offset")?)?;
        let parse_entry = |value: &Value| -> Result<Option<Entry>, AgentError> {
            if value.is_null() {
                return Ok(None);
            }
            let entry = Entry::parse(value)?;
            if entry.project != "default" {
                return Err(invalid());
            }
            Ok(Some(entry))
        };
        let before = parse_entry(field(&data, "before")?)?;
        let after = parse_entry(field(&data, "after")?)?;
        let pending = Self {
            epoch,
            offset,
            before,
            after,
        };
        pending.kind()?;
        Ok(pending)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, AgentError> {
        let mut value = json!({"epoch": self.epoch, "offset": self.offset});
        value["before"] = self.before.as_ref().map_or(Value::Null, Entry::value);
        value["after"] = self.after.as_ref().map_or(Value::Null, Entry::value);
        serde_json::to_vec(&value).map_err(|_| invalid())
    }

    pub fn id(&self) -> Result<&SessionId, AgentError> {
        self.before
            .as_ref()
            .or(self.after.as_ref())
            .map(|entry| &entry.id)
            .ok_or_else(invalid)
    }

    pub fn kind(&self) -> Result<TxKind, AgentError> {
        let next = self.epoch.checked_add(1).ok_or_else(invalid)?;
        match (&self.before, &self.after) {
            (None, Some(after)) if self.offset == 0 && after.generation == next => {
                Ok(TxKind::Create)
            }
            (Some(_), None) if self.offset == 0 => Ok(TxKind::Delete),
            (Some(old), Some(new)) if old.id == new.id && old.project == new.project => {
                if self.offset == 0
                    && old.generation <= self.epoch
                    && new.generation == next
                    && new.revision > old.revision
                {
                    return Ok(TxKind::Rewrite);
                }
                let append = self.offset > 0
                    && old.generation == new.generation
                    && old.generation <= self.epoch
                    && ((old.revision < new.revision && old.title == new.title)
                        || (old.revision == new.revision
                            && old.title.is_none()
                            && new.title.is_some()));
                if append {
                    return Ok(TxKind::Append);
                }
                Err(invalid())
            }
            _ => Err(invalid()),
        }
    }
}

pub(super) struct PendingFile {
    pub pending: Pending,
    pub bytes: Vec<u8>,
}

pub(super) fn read_pending(
    directory: &PrivateDirectory,
) -> Result<Option<PendingFile>, AgentError> {
    let bytes = match directory.read(OsStr::new(index::PENDING), PENDING_LIMIT) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return Err(invalid()),
        Err(error) => return Err(access(error)),
    };
    let pending = Pending::parse(&bytes)?;
    Ok(Some(PendingFile { pending, bytes }))
}

pub(super) fn require_no_pending(directory: &PrivateDirectory) -> Result<(), AgentError> {
    if read_pending(directory)?.is_some() {
        return Err(store_error(
            "session publication requires recovery; reopen the store",
        ));
    }
    Ok(())
}

pub(super) fn open_file(
    directory: &PrivateDirectory,
    name: &str,
) -> Result<Option<PrivateStream>, AgentError> {
    match directory.open_stream(OsStr::new(name)) {
        Ok(stream) => Ok(Some(stream)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(access(error)),
    }
}

pub(super) fn file_epoch(
    directory: &PrivateDirectory,
    name: &str,
) -> Result<Option<u64>, AgentError> {
    let Some(stream) = open_file(directory, name)? else {
        return Ok(None);
    };
    let (_, epoch) = index::Index::read_header(DataFile::new(stream))?;
    Ok(Some(epoch))
}

pub(super) fn fold_file(
    directory: &PrivateDirectory,
    name: &str,
    entry: &Entry,
) -> Result<Log<()>, AgentError> {
    let stream = open_file(directory, name)?.ok_or_else(invalid)?;
    let log = Log::fold(DataFile::new(stream), entry.clone())?;
    Ok(log.with_file(()))
}

pub(super) fn validate_pair_all(directory: &PrivateDirectory) -> Result<(), AgentError> {
    let Some(index_stream) = open_file(directory, index::INDEX)? else {
        return Err(invalid());
    };
    let Some(bindings_stream) = open_file(directory, index::BINDINGS)? else {
        return Err(invalid());
    };
    let (input, epoch) = index::Index::read_header(DataFile::new(index_stream))?;
    let mut rows = index::Index::read_bindings(DataFile::new(bindings_stream), input, epoch)?;
    while rows.next()?.is_some() {}
    Ok(())
}

pub(super) fn validate_pair_names(
    directory: &PrivateDirectory,
    index_name: &str,
    bindings_name: &str,
    epoch: u64,
    id: &SessionId,
    expected: Option<&Entry>,
) -> Result<bool, AgentError> {
    let Some(index_stream) = open_file(directory, index_name)? else {
        return Ok(false);
    };
    let Some(bindings_stream) = open_file(directory, bindings_name)? else {
        return Ok(false);
    };
    let (input, actual_epoch) = index::Index::read_header(DataFile::new(index_stream))?;
    if actual_epoch != epoch {
        return Ok(false);
    }
    let mut rows =
        index::Index::read_bindings(DataFile::new(bindings_stream), input, actual_epoch)?;
    let mut found = false;
    while let Some(row) = rows.next()? {
        if &row.id == id {
            if expected != Some(&row) {
                return Ok(false);
            }
            found = true;
        }
    }
    Ok(found == expected.is_some())
}

fn binding_line(input: &mut BufReader<DataFile>) -> Result<Vec<u8>, AgentError> {
    let mut line = Vec::new();
    input
        .take(4097)
        .read_until(b'\n', &mut line)
        .map_err(io_error)?;
    if line.len() > 4096 || line.pop() != Some(b'\n') {
        return Err(invalid());
    }
    Ok(line)
}

/// Validate one bindings document without a paired index and report whether
/// it contains the selected session key.
fn validate_bindings_file(
    directory: &PrivateDirectory,
    name: &str,
    id: &SessionId,
) -> Result<Option<bool>, AgentError> {
    let Some(stream) = open_file(directory, name)? else {
        return Ok(None);
    };
    let mut input = BufReader::new(DataFile::new(stream));
    if binding_line(&mut input)? != b"{" {
        return Err(invalid());
    }
    let mut previous: Option<SessionId> = None;
    let mut found = false;
    loop {
        let line = binding_line(&mut input)?;
        if line == b"}" {
            if !input.fill_buf().map_err(io_error)?.is_empty() {
                return Err(invalid());
            }
            return Ok(Some(found));
        }
        let pair = if previous.is_some() {
            line.strip_prefix(b",").ok_or_else(invalid)?
        } else {
            &line
        };
        let map = document(&[b"{".as_slice(), pair, b"}"].concat())?;
        let object = map.as_object().ok_or_else(invalid)?;
        if object.len() != 1 {
            return Err(invalid());
        }
        let (key, value) = object.iter().next().ok_or_else(invalid)?;
        let session = SessionId::new(key.clone()).map_err(|_| invalid())?;
        if value.as_str() != Some("default") {
            return Err(invalid());
        }
        if previous
            .as_ref()
            .is_some_and(|previous| previous.as_str() >= session.as_str())
        {
            return Err(invalid());
        }
        if &session == id {
            found = true;
        }
        previous = Some(session);
    }
}

pub(super) fn publish_new_bytes(
    directory: &PrivateDirectory,
    name: &str,
    bytes: &[u8],
) -> Result<FileStamp, AgentError> {
    let mut stage = directory.stage_new().map_err(access)?;
    if let Err(error) = stage.write_all(bytes) {
        return Err(io_error(error));
    }
    let stamp = stage.publish_new(OsStr::new(name)).map_err(access)?;
    directory.sync_namespace().map_err(io_error)?;
    Ok(stamp)
}

pub(super) fn move_file(
    directory: &PrivateDirectory,
    from: &str,
    to: &str,
) -> Result<(), AgentError> {
    let stream = open_file(directory, from)?.ok_or_else(invalid)?;
    let stamp = stream.stamp().map_err(io_error)?;
    drop(stream);
    directory
        .move_existing_new(OsStr::new(from), stamp, OsStr::new(to))
        .map_err(access)?;
    directory.sync_namespace().map_err(io_error)?;
    Ok(())
}

pub(super) fn retire_named(directory: &PrivateDirectory, name: &str) -> Result<bool, AgentError> {
    let Some(stream) = open_file(directory, name)? else {
        return Ok(false);
    };
    let stamp = stream.stamp().map_err(io_error)?;
    drop(stream);
    directory
        .retire_existing(OsStr::new(name), stamp)
        .map_err(access)?;
    directory.sync_namespace().map_err(io_error)?;
    Ok(true)
}

pub(super) fn retire_if_present(
    directory: &PrivateDirectory,
    name: &str,
) -> Result<(), AgentError> {
    let _ = retire_named(directory, name)?;
    Ok(())
}

pub(super) fn write_pending(
    directory: &PrivateDirectory,
    pending: &Pending,
) -> Result<(), AgentError> {
    let bytes = pending.to_bytes()?;
    publish_new_bytes(directory, index::PENDING, &bytes)?;
    Ok(())
}

pub(super) fn clear_pending(directory: &PrivateDirectory) -> Result<(), AgentError> {
    retire_if_present(directory, index::PENDING)
}

pub(super) fn stage_metadata(
    directory: &PrivateDirectory,
    epoch: u64,
    id: &SessionId,
    before: Option<&Entry>,
    after: Option<&Entry>,
) -> Result<(), AgentError> {
    let next = epoch.checked_add(1).ok_or_else(invalid)?;
    if !validate_pair_names(directory, index::INDEX, index::BINDINGS, epoch, id, before)? {
        return Err(invalid());
    }
    let bindings_changed = before.is_none() || after.is_none();
    let index_stream = open_file(directory, index::INDEX)?.ok_or_else(invalid)?;
    let bindings_stream = open_file(directory, index::BINDINGS)?.ok_or_else(invalid)?;
    let (input, current_epoch) = index::Index::read_header(DataFile::new(index_stream))?;
    if current_epoch != epoch {
        return Err(invalid());
    }
    let mut current =
        index::Index::read_bindings(DataFile::new(bindings_stream), input, current_epoch)?;
    let mut index_stage = directory.stage_new().map_err(access)?;
    if let Err(error) = index_stage.write_all(index::header(next).as_bytes()) {
        return Err(io_error(error));
    }
    let mut bindings_stage = if bindings_changed {
        let mut stage = directory.stage_new().map_err(access)?;
        if let Err(error) = stage.write_all(b"{\n") {
            return Err(io_error(error));
        }
        Some(stage)
    } else {
        None
    };
    let mut replacement = after;
    let mut found = false;
    let mut separator: &[u8] = b"";
    while let Some(row) = current.next()? {
        if row.id.as_str() >= id.as_str()
            && let Some(entry) = replacement.take()
        {
            emit_staged_row(
                &mut index_stage,
                bindings_stage.as_mut(),
                &mut separator,
                entry,
            )?;
        }
        if &row.id == id {
            if Some(&row) != before {
                return Err(invalid());
            }
            found = true;
        } else {
            emit_staged_row(
                &mut index_stage,
                bindings_stage.as_mut(),
                &mut separator,
                &row,
            )?;
        }
    }
    if found != before.is_some() {
        return Err(invalid());
    }
    if let Some(entry) = replacement {
        emit_staged_row(
            &mut index_stage,
            bindings_stage.as_mut(),
            &mut separator,
            entry,
        )?;
    }
    if let Err(error) = index_stage.write_all(b"]\n") {
        return Err(io_error(error));
    }
    if let Some(stage) = bindings_stage.as_mut()
        && let Err(error) = stage.write_all(b"}\n")
    {
        return Err(io_error(error));
    }
    index_stage
        .publish_new(OsStr::new(index::STAGED))
        .map_err(access)?;
    if let Some(stage) = bindings_stage
        && let Err(error) = stage.publish_new(OsStr::new(index::PROJECTS_NEW))
    {
        let _ = retire_named(directory, index::STAGED);
        return Err(access(error));
    }
    directory.sync_namespace().map_err(io_error)?;
    let staged_bindings = if bindings_changed {
        index::PROJECTS_NEW
    } else {
        index::BINDINGS
    };
    if !validate_pair_names(directory, index::STAGED, staged_bindings, next, id, after)? {
        let _ = retire_named(directory, index::STAGED);
        if bindings_changed {
            let _ = retire_named(directory, index::PROJECTS_NEW);
        }
        return Err(invalid());
    }
    Ok(())
}

fn write_index_row(
    stage: &mut nxa_windows::ntfs::PrivateStage<'_>,
    row: &Entry,
) -> Result<(), AgentError> {
    let bytes = serde_json::to_vec(&row.index_value()).map_err(|_| invalid())?;
    stage
        .write_all(b",")
        .and_then(|_| stage.write_all(&bytes))
        .and_then(|_| stage.write_all(b"\n"))
        .map_err(io_error)
}

fn emit_staged_row(
    index_stage: &mut nxa_windows::ntfs::PrivateStage<'_>,
    bindings: Option<&mut nxa_windows::ntfs::PrivateStage<'_>>,
    separator: &mut &[u8],
    row: &Entry,
) -> Result<(), AgentError> {
    if let Some(stage) = bindings {
        let id_bytes = serde_json::to_vec(&json!(row.id.as_str())).map_err(|_| invalid())?;
        let project_bytes = serde_json::to_vec(&json!(row.project)).map_err(|_| invalid())?;
        stage
            .write_all(separator)
            .and_then(|_| stage.write_all(&id_bytes))
            .and_then(|_| stage.write_all(b":"))
            .and_then(|_| stage.write_all(&project_bytes))
            .and_then(|_| stage.write_all(b"\n"))
            .map_err(io_error)?;
        *separator = b",";
    }
    write_index_row(index_stage, row)
}

pub(super) fn stage_body_bytes(
    directory: &PrivateDirectory,
    name: &str,
    bytes: &[u8],
) -> Result<FileStamp, AgentError> {
    publish_new_bytes(directory, name, bytes)
}

fn update_file(
    directory: &PrivateDirectory,
    expected: FileStamp,
    end: u64,
    bytes: &[u8],
) -> Result<FileStamp, AgentError> {
    let size = expected.size();
    if size < end {
        return Err(invalid());
    }
    let mut update = directory
        .open_update(OsStr::new(BODY), expected)
        .map_err(access)?;
    if size > end {
        update.truncate(end).map_err(access)?;
    }
    if !bytes.is_empty() {
        return update.append(end, bytes).map_err(access);
    }
    if size > end {
        return update.stamp().map_err(access);
    }
    update.flush().map_err(access)
}

pub(super) fn append_body_bytes(
    directory: &PrivateDirectory,
    expected: FileStamp,
    end: u64,
    bytes: &[u8],
) -> Result<FileStamp, AgentError> {
    update_file(directory, expected, end, bytes)
}

pub(super) fn open_writer_state(
    directory: &PrivateDirectory,
    entry: &Entry,
) -> Result<(Log<()>, FileStamp), AgentError> {
    let stream = open_file(directory, BODY)?.ok_or_else(invalid)?;
    let raw = stream.stamp().map_err(io_error)?;
    let log = Log::fold(DataFile::new(stream), entry.clone())?;
    let end = log.end;
    if raw.size() < end {
        return Err(invalid());
    }
    let mut detached = log.with_file(());
    let next = update_file(directory, raw, end, &[])?;
    detached.set_stamp(Stamp::from_raw(next));
    Ok((detached, next))
}

fn body_kind(
    directory: &PrivateDirectory,
    name: &str,
    old: &Entry,
    new: &Entry,
) -> Result<Option<BodyKind>, AgentError> {
    let Some(stream) = open_file(directory, name)? else {
        return Ok(None);
    };
    if Log::fold(DataFile::new(stream), old.clone()).is_ok() {
        return Ok(Some(BodyKind::Old));
    }
    let Some(stream) = open_file(directory, name)? else {
        return Ok(None);
    };
    if Log::fold(DataFile::new(stream), new.clone()).is_ok() {
        return Ok(Some(BodyKind::New));
    }
    Err(invalid())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyKind {
    Old,
    New,
}

fn verify_rewrite_evidence(
    directory: &PrivateDirectory,
    old_name: &str,
    new_name: &str,
    old: &Entry,
    new: &Entry,
) -> Result<(), AgentError> {
    let old_stream = open_file(directory, old_name)?.ok_or_else(invalid)?;
    let new_stream = open_file(directory, new_name)?.ok_or_else(invalid)?;
    let old_log = Log::fold(DataFile::new(old_stream), old.clone())?;
    let new_log = Log::fold(DataFile::new(new_stream), new.clone())?;
    old_log.verify_evidence(&new_log)
}

fn body_create(directory: &PrivateDirectory, pending: &Pending) -> Result<(), AgentError> {
    let after = pending.after.as_ref().ok_or_else(invalid)?;
    if open_file(directory, BODY_BACKUP)?.is_some() {
        return Err(invalid());
    }
    let live = match open_file(directory, BODY)? {
        Some(stream) => {
            Log::fold(DataFile::new(stream), after.clone())?;
            true
        }
        None => false,
    };
    let stage = match open_file(directory, index::INITIAL)? {
        Some(stream) => {
            Log::fold(DataFile::new(stream), after.clone())?;
            true
        }
        None => false,
    };
    match (live, stage) {
        (true, false) => {}
        (false, true) => {
            move_file(directory, index::INITIAL, BODY)?;
            let stream = open_file(directory, BODY)?.ok_or_else(invalid)?;
            Log::fold(DataFile::new(stream), after.clone())?;
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

fn body_delete(directory: &PrivateDirectory, pending: &Pending) -> Result<(), AgentError> {
    let before = pending.before.as_ref().ok_or_else(invalid)?;
    if open_file(directory, index::INITIAL)?.is_some()
        || open_file(directory, BODY_BACKUP)?.is_some()
    {
        return Err(invalid());
    }
    if let Some(stream) = open_file(directory, BODY)? {
        Log::fold(DataFile::new(stream), before.clone())?;
        let stream = open_file(directory, BODY)?.ok_or_else(invalid)?;
        let stamp = stream.stamp().map_err(io_error)?;
        drop(stream);
        directory
            .retire_existing(OsStr::new(BODY), stamp)
            .map_err(access)?;
        directory.sync_namespace().map_err(io_error)?;
    }
    Ok(())
}

fn metadata_published(
    directory: &PrivateDirectory,
    pending: &Pending,
    bindings_changed: bool,
) -> Result<bool, AgentError> {
    let epoch = pending.epoch.checked_add(1).ok_or_else(invalid)?;
    let id = pending.id()?;
    let bindings = if bindings_changed {
        index::PROJECTS_NEW
    } else {
        index::BINDINGS
    };
    if file_epoch(directory, index::INDEX)? == Some(epoch)
        && validate_pair_names(
            directory,
            index::INDEX,
            bindings,
            epoch,
            id,
            pending.after.as_ref(),
        )?
    {
        return Ok(true);
    }
    Ok(false)
}

fn body_rewrite(directory: &PrivateDirectory, pending: &Pending) -> Result<(), AgentError> {
    let old = pending.before.as_ref().ok_or_else(invalid)?;
    let new = pending.after.as_ref().ok_or_else(invalid)?;
    let live = body_kind(directory, BODY, old, new)?;
    let stage = body_kind(directory, index::INITIAL, old, new)?;
    let backup = body_kind(directory, BODY_BACKUP, old, new)?;
    if stage == Some(BodyKind::Old) || backup == Some(BodyKind::New) {
        return Err(invalid());
    }
    match (live, stage, backup) {
        (Some(BodyKind::Old), Some(BodyKind::New), None) => {
            verify_rewrite_evidence(directory, BODY, index::INITIAL, old, new)?;
            move_file(directory, BODY, BODY_BACKUP)?;
            move_file(directory, index::INITIAL, BODY)?;
        }
        (None, Some(BodyKind::New), Some(BodyKind::Old)) => {
            verify_rewrite_evidence(directory, BODY_BACKUP, index::INITIAL, old, new)?;
            move_file(directory, index::INITIAL, BODY)?;
        }
        (Some(BodyKind::New), None, Some(BodyKind::Old)) => {
            verify_rewrite_evidence(directory, BODY_BACKUP, BODY, old, new)?;
        }
        (Some(BodyKind::New), None, None) => {
            if !metadata_published(directory, pending, false)? {
                return Err(invalid());
            }
        }
        _ => return Err(invalid()),
    }
    let stream = open_file(directory, BODY)?.ok_or_else(invalid)?;
    Log::fold(DataFile::new(stream), new.clone())?;
    Ok(())
}

fn body_append(directory: &PrivateDirectory, pending: &Pending) -> Result<bool, AgentError> {
    let old = pending.before.as_ref().ok_or_else(invalid)?;
    let new = pending.after.as_ref().ok_or_else(invalid)?;
    let stream = open_file(directory, BODY)?.ok_or_else(invalid)?;
    let raw = stream.stamp().map_err(io_error)?;
    let (complete, detached) =
        log::inspect_append(DataFile::new(stream), old, new, pending.offset)?;
    let end = detached.end;
    let update = update_file(directory, raw, end, &[])?;
    let _ = update;
    if !complete && raw.size() < pending.offset {
        return Err(invalid());
    }
    Ok(complete)
}

fn pivot_state(
    directory: &PrivateDirectory,
    pending: &Pending,
    bindings_changed: bool,
) -> Result<(), AgentError> {
    let epoch = pending.epoch;
    let next = epoch.checked_add(1).ok_or_else(invalid)?;
    let id = pending.id()?;

    let live_epoch = file_epoch(directory, index::INDEX)?;
    let stage_epoch = file_epoch(directory, index::STAGED)?;
    let backup_epoch = file_epoch(directory, INDEX_BACKUP)?;
    let projects_live = open_file(directory, index::BINDINGS)?.is_some();
    let projects_stage = open_file(directory, index::PROJECTS_NEW)?.is_some();
    let projects_backup = open_file(directory, PROJECTS_BACKUP)?.is_some();

    if !bindings_changed {
        if projects_stage || projects_backup {
            return Err(invalid());
        }
        let new_pair = |dir: &PrivateDirectory, index_name: &str| -> Result<bool, AgentError> {
            validate_pair_names(
                dir,
                index_name,
                index::BINDINGS,
                next,
                id,
                pending.after.as_ref(),
            )
        };
        let old_pair = |dir: &PrivateDirectory, index_name: &str| -> Result<bool, AgentError> {
            validate_pair_names(
                dir,
                index_name,
                index::BINDINGS,
                epoch,
                id,
                pending.before.as_ref(),
            )
        };
        match (live_epoch, stage_epoch, backup_epoch) {
            (Some(current), None, None) if current == next => {
                if !projects_live || !new_pair(directory, index::INDEX)? {
                    return Err(invalid());
                }
            }
            (Some(current), None, Some(backup)) if current == next && backup == epoch => {
                if !projects_live
                    || !new_pair(directory, index::INDEX)?
                    || !old_pair(directory, INDEX_BACKUP)?
                {
                    return Err(invalid());
                }
                retire_named(directory, INDEX_BACKUP)?;
            }
            (Some(current), Some(staged), None) if current == epoch && staged == next => {
                if !projects_live
                    || !old_pair(directory, index::INDEX)?
                    || !new_pair(directory, index::STAGED)?
                {
                    return Err(invalid());
                }
                move_file(directory, index::INDEX, INDEX_BACKUP)?;
                move_file(directory, index::STAGED, index::INDEX)?;
                if !new_pair(directory, index::INDEX)? {
                    return Err(invalid());
                }
                retire_named(directory, INDEX_BACKUP)?;
            }
            (None, Some(staged), Some(backup)) if staged == next && backup == epoch => {
                if !projects_live
                    || !old_pair(directory, INDEX_BACKUP)?
                    || !new_pair(directory, index::STAGED)?
                {
                    return Err(invalid());
                }
                move_file(directory, index::STAGED, index::INDEX)?;
                if !new_pair(directory, index::INDEX)? {
                    return Err(invalid());
                }
                retire_named(directory, INDEX_BACKUP)?;
            }
            _ => return Err(invalid()),
        }
        return Ok(());
    }

    // Changed bindings (create/delete): identify at most one old and one new
    // index, and classify every binding file by pair validation with them.
    let classify_index =
        |name: Option<u64>, expected: u64| -> Option<bool> { name.map(|value| value == expected) };
    let old_index = [(index::INDEX, live_epoch), (INDEX_BACKUP, backup_epoch)]
        .into_iter()
        .filter(|(_, value)| classify_index(*value, epoch) == Some(true))
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    let new_index = [(index::INDEX, live_epoch), (index::STAGED, stage_epoch)]
        .into_iter()
        .filter(|(_, value)| classify_index(*value, next) == Some(true))
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    if old_index.len() > 1 || new_index.len() != 1 {
        return Err(invalid());
    }
    if live_epoch.is_some_and(|e| e != epoch && e != next)
        || stage_epoch.is_some_and(|e| e != next)
        || backup_epoch.is_some_and(|e| e != epoch)
    {
        return Err(invalid());
    }
    let old_index = old_index.into_iter().next();
    let new_index = new_index[0];

    let target_is_new = pending.before.is_none();
    let mut new_binding: Option<&'static str> = None;
    let mut old_binding: Option<&'static str> = None;
    for (name, exists) in [
        (index::BINDINGS, projects_live),
        (index::PROJECTS_NEW, projects_stage),
        (PROJECTS_BACKUP, projects_backup),
    ] {
        if !exists {
            continue;
        }
        let present = validate_bindings_file(directory, name, id)?.ok_or_else(invalid)?;
        let is_new = present == target_is_new;
        if is_new {
            if new_binding.replace(name).is_some() {
                return Err(invalid());
            }
        } else if old_binding.replace(name).is_some() {
            return Err(invalid());
        }
    }
    let new_binding = new_binding.ok_or_else(invalid)?;
    if new_binding == PROJECTS_BACKUP || old_binding == Some(index::PROJECTS_NEW) {
        return Err(invalid());
    }
    if !validate_pair_names(
        directory,
        new_index,
        new_binding,
        next,
        id,
        pending.after.as_ref(),
    )? {
        return Err(invalid());
    }
    if let (Some(old_index), Some(old_binding)) = (old_index, old_binding)
        && !validate_pair_names(
            directory,
            old_index,
            old_binding,
            epoch,
            id,
            pending.before.as_ref(),
        )?
    {
        return Err(invalid());
    }

    // Index publication.
    match (new_index, old_index) {
        (index::INDEX, _) => {
            if stage_epoch.is_some() {
                return Err(invalid());
            }
        }
        (index::STAGED, Some(old)) => {
            if old == index::INDEX {
                move_file(directory, index::INDEX, INDEX_BACKUP)?;
            }
            move_file(directory, index::STAGED, index::INDEX)?;
        }
        (index::STAGED, None) => {
            move_file(directory, index::STAGED, index::INDEX)?;
        }
        _ => return Err(invalid()),
    }
    // Bindings publication.
    match (new_binding, old_binding) {
        (index::BINDINGS, _) => {
            if projects_stage {
                return Err(invalid());
            }
        }
        (index::PROJECTS_NEW, Some(old)) => {
            if old == index::BINDINGS {
                move_file(directory, index::BINDINGS, PROJECTS_BACKUP)?;
            }
            move_file(directory, index::PROJECTS_NEW, index::BINDINGS)?;
        }
        (index::PROJECTS_NEW, None) => {
            move_file(directory, index::PROJECTS_NEW, index::BINDINGS)?;
        }
        _ => return Err(invalid()),
    }

    if !validate_pair_names(
        directory,
        index::INDEX,
        index::BINDINGS,
        next,
        id,
        pending.after.as_ref(),
    )? {
        return Err(invalid());
    }
    if open_file(directory, PROJECTS_BACKUP)?.is_some()
        && open_file(directory, INDEX_BACKUP)?.is_some()
        && !validate_pair_names(
            directory,
            INDEX_BACKUP,
            PROJECTS_BACKUP,
            epoch,
            id,
            pending.before.as_ref(),
        )?
    {
        return Err(invalid());
    }
    retire_named(directory, PROJECTS_BACKUP)?;
    retire_named(directory, INDEX_BACKUP)?;
    Ok(())
}

pub(super) fn resolve_pending(
    directory: &PrivateDirectory,
    pending: &Pending,
) -> Result<(), AgentError> {
    let kind = pending.kind()?;
    let id = pending.id()?;
    let sessions = directory
        .open_existing_child(OsStr::new("sessions"))
        .map_err(access)?;
    let session_dir = sessions
        .open_existing_child(OsStr::new(&session_hex(id)))
        .map_err(access)?;
    match kind {
        TxKind::Create => {
            body_create(&session_dir, pending)?;
            pivot_state(directory, pending, true)?;
        }
        TxKind::Delete => {
            body_delete(&session_dir, pending)?;
            pivot_state(directory, pending, true)?;
        }
        TxKind::Rewrite => {
            body_rewrite(&session_dir, pending)?;
            pivot_state(directory, pending, false)?;
            retire_named(&session_dir, BODY_BACKUP)?;
        }
        TxKind::Append => {
            let complete = body_append(&session_dir, pending)?;
            let live_epoch = file_epoch(directory, index::INDEX)?;
            let published = live_epoch == Some(pending.epoch.checked_add(1).ok_or_else(invalid)?);
            if !complete {
                if published {
                    return Err(invalid());
                }
                if !validate_pair_names(
                    directory,
                    index::INDEX,
                    index::BINDINGS,
                    pending.epoch,
                    id,
                    pending.before.as_ref(),
                )? {
                    return Err(invalid());
                }
                if open_file(directory, index::PROJECTS_NEW)?.is_some()
                    || open_file(directory, PROJECTS_BACKUP)?.is_some()
                    || open_file(directory, INDEX_BACKUP)?.is_some()
                {
                    return Err(invalid());
                }
                retire_named(directory, index::STAGED)?;
            } else {
                pivot_state(directory, pending, false)?;
            }
        }
    }
    clear_pending(directory)?;
    Ok(())
}

pub(super) fn stage_rewrite_body(
    session_dir: &PrivateDirectory,
    plan: &log::rewrite::Plan<'_>,
    target: &Entry,
) -> Result<FileStamp, AgentError> {
    let mut stage = session_dir.stage_new().map_err(access)?;
    plan.emit(target, &mut |bytes| {
        stage.write_all(bytes).map_err(io_error)
    })?;
    let stamp = stage
        .publish_new(OsStr::new(index::INITIAL))
        .map_err(access)?;
    if let Err(error) = session_dir.sync_namespace() {
        let _ = retire_named(session_dir, index::INITIAL);
        return Err(io_error(error));
    }
    Ok(stamp)
}

pub(super) fn validate_staged_rewrite(
    session_dir: &PrivateDirectory,
    plan: &log::rewrite::Plan<'_>,
    target: &Entry,
) -> Result<(), AgentError> {
    let stream = open_file(session_dir, index::INITIAL)?.ok_or_else(invalid)?;
    let staged = Log::fold(DataFile::new(stream), target.clone())?;
    plan.verify_stage(&staged)
}

pub(super) fn fold_stage_body(
    session_dir: &PrivateDirectory,
    entry: &Entry,
) -> Result<Log<()>, AgentError> {
    fold_file(session_dir, index::INITIAL, entry)
}

pub(super) fn stage_create_body(
    session_dir: &PrivateDirectory,
    entry: &Entry,
    checkpoint_bytes: &[u8],
) -> Result<(), AgentError> {
    let body = log::initial(entry, checkpoint_bytes)?;
    stage_body_bytes(session_dir, index::INITIAL, &body)?;
    let _ = fold_stage_body(session_dir, entry)?;
    Ok(())
}
