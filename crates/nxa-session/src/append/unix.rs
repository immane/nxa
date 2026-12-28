//! Unix file identity, positioned I/O and coordination for revision 6.

use super::*;
use std::io::{Seek, SeekFrom};
use std::os::unix::fs::{FileExt, MetadataExt};

pub(super) use super::unified::Binding;
pub(super) type Root = PathBuf;
pub(super) type Directory = Path;
pub(super) type Location = Path;
pub(super) type DataFile = File;
pub(super) type Lease = File;
pub(super) type Stamp = fs::Metadata;
pub(super) type Stage = std::io::BufWriter<File>;

pub(super) fn stage(path: &Path) -> Result<Stage, AgentError> {
    Ok(Stage::new(create_private(path).map_err(io_error)?))
}

pub(super) fn finish_stage(mut file: Stage) -> Result<(), AgentError> {
    file.flush()
        .and_then(|_| file.get_ref().sync_all())
        .map_err(io_error)
}

pub(super) fn optional(path: &Path) -> Result<Option<File>, AgentError> {
    open_operations(path, false, false)
}

pub(super) fn sync_parent(directory: &Path) -> Result<(), AgentError> {
    sync_directory(directory)
}

pub(super) fn private(file: &File) -> Result<Stamp, AgentError> {
    let meta = file.metadata().map_err(io_error)?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(invalid());
    }
    Ok(meta)
}

pub(super) fn check_directory(path: &Path) -> Result<(), AgentError> {
    let meta = fs::symlink_metadata(path).map_err(io_error)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn existing(path: &Path, write: bool) -> Result<File, AgentError> {
    let file = open_operations(path, write, false)?.ok_or_else(invalid)?;
    private(&file)?;
    Ok(file)
}

pub(super) fn lock_file(path: &Path) -> Result<File, AgentError> {
    let file = open_operations(path, true, true)?.ok_or_else(invalid)?;
    private(&file)?;
    Ok(file)
}

pub(super) fn same_file(a: &Stamp, b: &Stamp) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

// A retry lookup must not disturb an in-progress sequential fold.
pub(super) struct Cursor<'a> {
    file: &'a File,
    pos: u64,
}

impl Read for Cursor<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read_at(buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

pub(super) fn reader(file: &File, pos: u64) -> BufReader<Cursor<'_>> {
    BufReader::new(Cursor { file, pos })
}

pub(super) fn append(file: &mut File, end: u64, bytes: &[u8]) -> Result<(), AgentError> {
    if file.seek(SeekFrom::End(0)).map_err(io_error)? != end {
        return Err(invalid());
    }
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(io_error)
}

// Called only under the exclusive session lease. A surviving complete
// record must also be flushed before an idempotent retry can succeed.
pub(super) fn reconcile(file: &File, end: u64, truncate: bool) -> Result<(), AgentError> {
    if truncate {
        file.set_len(end).map_err(io_error)?;
    }
    file.sync_all().map_err(io_error)
}

pub(super) fn publish_stage(stage: &Path, target: &Path) -> Result<(), AgentError> {
    fs::rename(stage, target).map_err(io_error)
}

pub(super) fn publish_bytes(path: &Path, bytes: &[u8]) -> Result<(), AgentError> {
    atomic_write(path, bytes, &mut false, sync_directory)
}

pub(super) fn present(path: &Path) -> Result<bool, AgentError> {
    path.try_exists().map_err(io_error)
}

pub(super) fn remove_existing(path: &Path) -> Result<(), AgentError> {
    fs::remove_file(path).map_err(io_error)
}

pub(super) fn remove_if_present(path: &Path) -> Result<(), AgentError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(e)),
    }
}

impl AppendOnlySessionStore {
    pub(super) fn prepare_layout(&self) -> Result<(), AgentError> {
        prepare_directory(&self.root.join("sessions"))?;
        prepare_directory(&self.root.join("locks"))?;
        sync_directory(&self.root)
    }

    pub(super) fn directory(&self, id: &SessionId) -> PathBuf {
        self.root.join("sessions").join(session_hex(id))
    }

    pub(super) fn prepare_session(&self, id: &SessionId) -> Result<(), AgentError> {
        let parent = self.root.join("sessions");
        check_directory(&parent)?;
        prepare_directory(&self.directory(id))?;
        sync_directory(&parent)
    }

    pub(super) fn body(&self, id: &SessionId, write: bool) -> Result<File, AgentError> {
        check_directory(&self.root.join("sessions"))?;
        let dir = self.directory(id);
        check_directory(&dir)?;
        existing(&dir.join(EVENTS), write)
    }

    pub(super) fn ensure_index(&self) -> Result<(), AgentError> {
        let path = self.root.join(index::INDEX);
        if present(&path)? {
            return Ok(());
        }
        for item in fs::read_dir(&self.root).map_err(io_error)? {
            let item = item.map_err(io_error)?;
            if !matches!(
                item.file_name().to_str(),
                Some("index.lock" | "session-store.lock" | index::BINDINGS)
            ) {
                return Err(store_error(
                    "session directory is not empty; explicit migration required",
                ));
            }
        }
        let bindings = self.root.join(index::BINDINGS);
        const EMPTY_BINDINGS: &[u8; 4] = b"{\n}\n";
        if let Some(mut file) = open_operations(&bindings, false, false)? {
            // An interrupted first publication can leave only the empty map.
            // Check the pinned handle rather than reopening it as a snapshot.
            let mut bytes = [0; EMPTY_BINDINGS.len()];
            if private(&file)?.len() != bytes.len() as u64
                || file.read_exact(&mut bytes).is_err()
                || &bytes != EMPTY_BINDINGS
            {
                return Err(invalid());
            }
        } else {
            publish_bytes(&bindings, EMPTY_BINDINGS)?;
        }
        let mut empty = index::header(0);
        empty.push_str("]\n");
        publish_bytes(&path, empty.as_bytes())
    }

    pub(super) fn binding_stamp(&self) -> Result<Stamp, AgentError> {
        fs::symlink_metadata(self.root.join(index::BINDINGS)).map_err(io_error)
    }

    pub(super) fn event_stamp(&self, id: &SessionId) -> Result<Stamp, AgentError> {
        let meta = fs::symlink_metadata(self.directory(id).join(EVENTS)).map_err(io_error)?;
        if meta.nlink() != 1 || !meta.is_file() {
            return Err(invalid());
        }
        Ok(meta)
    }

    // Inspection and maintenance require existing locks, even for a writer.
    fn open_lock(&self, path: &Path) -> Result<File, AgentError> {
        if self.mode == StoreMode::Normal {
            lock_file(path)
        } else {
            existing(path, false)
        }
    }

    pub(super) fn index_lock(&self) -> Result<File, AgentError> {
        let file = self.open_lock(&self.root.join("index.lock"))?;
        file.lock().map_err(io_error)?;
        Ok(file)
    }

    pub(super) fn lease(&self, id: &SessionId, write: bool) -> Result<File, AgentError> {
        let path = self.root.join("locks");
        check_directory(&path)?;
        let mut name = session_hex(id);
        name.push_str(".lock");
        let file = self.open_lock(&path.join(name))?;
        let result = if write {
            file.try_lock()
        } else {
            file.try_lock_shared()
        };
        result.map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => busy_lease_error(),
            std::fs::TryLockError::Error(error) => io_error(error),
        })?;
        Ok(file)
    }
}
