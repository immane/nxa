//! Exclusive updates to an existing private data file.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::sync::Arc;

use windows_sys::Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_READONLY, FILE_GENERIC_WRITE, FILE_READ_DATA,
};

use super::{
    PrivateDirectory, SecurityDescriptor, changed_journal, data_component, not_private,
    sharing_violation, verify_descriptor, verify_unnamed_data_stream,
};
use crate::ntfs::{FileStamp, file_stamp, open_at};

/// Exclusive handle for an existing private data file.
///
/// This primitive is format-agnostic: the caller checks record boundaries and
/// owns the session lease. It pins the opened file, its parent and the
/// verified ancestor chain by handle, never by path, and rejects publication
/// or unlink through this handle. Successful mutations flush data and metadata
/// before returning a fresh stamp. A failed write or flush poisons the handle
/// for further writes until it is reopened; [`Self::flush`] remains available
/// to resolve uncertainty but does not clear the poison state.
pub struct PrivateUpdate {
    file: File,
    parent: File,
    _ancestors: Vec<File>,
    _base: Arc<[File]>,
    stamp: FileStamp,
    poisoned: bool,
    io: IoOps,
}

impl PrivateDirectory {
    /// Open an existing private regular file for exclusive, format-agnostic
    /// updates. The file must have the validated current-user owner and DACL,
    /// one live link, no read-only attribute, no reparse point, and only the
    /// unnamed `$DATA` stream. `expected` must match the stamp observed on the
    /// same opened handle before any update is returned.
    pub fn open_update(&self, name: &OsStr, expected: FileStamp) -> io::Result<PrivateUpdate> {
        let leaf = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        let file = open_at(
            &self.directory,
            &leaf,
            FILE_READ_DATA | FILE_GENERIC_WRITE,
            0, // Exclusive data access, including no delete or attribute sharing.
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )
        .map_err(|error| sharing_violation(error, "private NTFS update is busy"))?;
        verify_descriptor(&file, &security)?;
        verify_descriptor(&self.directory, &security)?;
        verify_unnamed_data_stream(&file)?;
        let stamp = file_stamp(&file)?;
        if !stamp.has_single_link() || stamp.attributes & FILE_ATTRIBUTE_READONLY != 0 {
            return Err(not_private());
        }
        if stamp != expected {
            return Err(changed_journal());
        }
        let parent = self.directory.try_clone()?;
        let ancestors = self
            .ancestors
            .iter()
            .map(File::try_clone)
            .collect::<io::Result<Vec<_>>>()?;
        let base = Arc::clone(&self.base);
        Ok(PrivateUpdate {
            file,
            parent,
            _ancestors: ancestors,
            _base: base,
            stamp,
            poisoned: false,
            io: IoOps::default(),
        })
    }
}

impl PrivateUpdate {
    /// Append bytes at the expected committed end without scanning the existing
    /// prefix or applying a total-size quota. The current length must equal
    /// `expected_end`. A successful append is flushed before its fresh stamp is
    /// returned; any write or flush failure poisons further writes.
    pub fn append(&mut self, expected_end: u64, bytes: &[u8]) -> io::Result<FileStamp> {
        self.ensure_writable()?;
        let length = u64::try_from(bytes.len()).map_err(|_| invalid_length())?;
        let new_end = expected_end
            .checked_add(length)
            .ok_or_else(invalid_length)?;
        if new_end > i64::MAX as u64 {
            return Err(invalid_length());
        }
        let current = self.preflight()?;
        if current.size() != expected_end {
            return Err(changed_journal());
        }
        self.commit_write(|update| {
            write_all_at(&mut update.file, &mut update.io, expected_end, bytes)?;
            update.sync_and_observe(new_end)
        })
    }

    /// Truncate to a caller-verified length strictly smaller than the current
    /// committed length. A successful truncation is flushed before its fresh
    /// stamp is returned; a failed truncation or flush poisons further writes.
    pub fn truncate(&mut self, length: u64) -> io::Result<FileStamp> {
        self.ensure_writable()?;
        let current = self.preflight()?;
        if length >= current.size() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private NTFS truncate length must be smaller than the current length",
            ));
        }
        self.commit_write(|update| {
            update.file.set_len(length)?;
            update.sync_and_observe(length)
        })
    }

    /// Explicitly flush the open handle and return a fresh stamp. On a healthy
    /// handle unexpected changes are refused instead of being adopted. After
    /// uncertainty this remains available and observes the actual state, but it
    /// does not clear the poison state, so writes still require a reopen.
    pub fn flush(&mut self) -> io::Result<FileStamp> {
        let healthy = !self.poisoned;
        if healthy {
            self.preflight()?;
        }
        self.sync_handle()?;
        let observed = match self.current() {
            Ok(stamp) => stamp,
            Err(error) => {
                self.poisoned = true;
                return Err(error);
            }
        };
        if healthy && observed != self.stamp {
            return Err(changed_journal());
        }
        self.stamp = observed;
        Ok(observed)
    }

    /// Observe the current file through the pinned handle and validate its
    /// owner, DACL, links, attributes, and unnamed-only stream layout.
    pub fn stamp(&self) -> io::Result<FileStamp> {
        self.current()
    }

    fn ensure_writable(&self) -> io::Result<()> {
        if self.poisoned {
            Err(io::Error::other(
                "private NTFS update is poisoned; reopen required",
            ))
        } else {
            Ok(())
        }
    }

    fn preflight(&self) -> io::Result<FileStamp> {
        let stamp = self.current()?;
        if stamp != self.stamp {
            return Err(changed_journal());
        }
        Ok(stamp)
    }

    fn current(&self) -> io::Result<FileStamp> {
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.parent, &security)?;
        verify_descriptor(&self.file, &security)?;
        verify_unnamed_data_stream(&self.file)?;
        let stamp = file_stamp(&self.file)?;
        if !stamp.has_single_link() || stamp.attributes & FILE_ATTRIBUTE_READONLY != 0 {
            return Err(not_private());
        }
        Ok(stamp)
    }

    fn commit_write(
        &mut self,
        operation: impl FnOnce(&mut Self) -> io::Result<FileStamp>,
    ) -> io::Result<FileStamp> {
        match operation(self) {
            Ok(stamp) => Ok(stamp),
            Err(_) => {
                self.poisoned = true;
                Err(uncertain())
            }
        }
    }

    fn sync_handle(&mut self) -> io::Result<()> {
        if self.io.flush(&self.file).is_err() {
            self.poisoned = true;
            return Err(uncertain());
        }
        Ok(())
    }

    fn sync_and_observe(&mut self, expected_size: u64) -> io::Result<FileStamp> {
        self.sync_handle()?;
        let stamp = self.current()?;
        if stamp.size() != expected_size {
            return Err(changed_journal());
        }
        self.stamp = stamp;
        Ok(stamp)
    }
}

fn invalid_length() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "private NTFS file length overflow",
    )
}

fn uncertain() -> io::Error {
    io::Error::other("private NTFS update is uncertain; reopen required")
}

fn write_all_at(file: &mut File, io: &mut IoOps, offset: u64, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    let mut written = 0usize;
    while written < bytes.len() {
        let count = io.write(file, &bytes[written..])?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "private NTFS write made no progress",
            ));
        }
        let remaining = bytes.len() - written;
        if count > remaining {
            return Err(io::Error::other("private NTFS write exceeded its buffer"));
        }
        written += count;
    }
    Ok(())
}

#[derive(Default)]
struct IoOps {
    #[cfg(test)]
    faults: Faults,
}

#[cfg(test)]
#[derive(Default)]
struct Faults {
    short_write: Option<usize>,
    write_error_after: Option<usize>,
    flush_error: bool,
}

impl IoOps {
    #[cfg(test)]
    fn write(&mut self, file: &mut File, bytes: &[u8]) -> io::Result<usize> {
        let mut length = bytes.len();
        if let Some(cap) = self.faults.short_write {
            length = length.min(cap);
        }
        if let Some(remaining) = self.faults.write_error_after.as_mut() {
            if *remaining == 0 {
                return Err(io::Error::other("injected private NTFS write failure"));
            }
            length = length.min(*remaining);
        }
        let result = file.write(&bytes[..length]);
        if let (Some(remaining), Ok(count)) = (self.faults.write_error_after.as_mut(), &result) {
            *remaining -= *count;
        }
        result
    }

    #[cfg(not(test))]
    fn write(&mut self, file: &mut File, bytes: &[u8]) -> io::Result<usize> {
        file.write(bytes)
    }

    #[cfg(test)]
    fn flush(&mut self, file: &File) -> io::Result<()> {
        if self.faults.flush_error {
            return Err(io::Error::other("injected private NTFS flush failure"));
        }
        file.sync_all()
    }

    #[cfg(not(test))]
    fn flush(&mut self, file: &File) -> io::Result<()> {
        file.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Wdk::Storage::FileSystem::{FILE_CREATE, FILE_OPEN_IF};
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA, READ_CONTROL,
    };

    use super::super::current_user_sid_text;
    use super::*;
    use crate::ntfs::open_at_with_security;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> io::Result<Self> {
            for _ in 0..32 {
                let path = std::env::temp_dir().join(format!(
                    "nxa-private-update-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error),
                }
            }
            Err(io::ErrorKind::AlreadyExists.into())
        }

        fn private(&self) -> io::Result<PrivateDirectory> {
            PrivateDirectory::open_or_create(&self.0, OsStr::new("private"))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("private update fixture cleanup failed: {error}");
            }
        }
    }

    fn expect_error<T>(result: io::Result<T>) -> io::Error {
        match result {
            Ok(_) => panic!("expected private update refusal"),
            Err(error) => error,
        }
    }

    fn assert_denied<T>(result: io::Result<T>) {
        let error = expect_error(result);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    }

    fn read_stamp(dir: &PrivateDirectory, name: &OsStr) -> io::Result<FileStamp> {
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&dir.directory, &security)?;
        let file = open_at(
            &dir.directory,
            &data_component(name)?,
            FILE_READ_DATA | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        verify_descriptor(&file, &security)?;
        file_stamp(&file)
    }

    fn create_file(dir: &PrivateDirectory, name: &OsStr, contents: &[u8]) -> io::Result<FileStamp> {
        {
            let mut writer = dir.try_writer()?;
            writer.create_new(name, contents)?;
        }
        read_stamp(dir, name)
    }

    #[test]
    fn append_and_truncate_sync_and_return_fresh_stamps() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new("events.jsonl");
        let original = create_file(&dir, name, b"one\n")?;
        let mut update = dir.open_update(name, original)?;
        assert_eq!(update.stamp()?, original);
        assert_eq!(
            expect_error(update.append(i64::MAX as u64, b"x")).kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            expect_error(update.append(i64::MAX as u64 + 1, b"")).kind(),
            io::ErrorKind::InvalidData
        );

        for end in [0, 3, 5] {
            let error = expect_error(update.append(end, b"two\n"));
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        }
        assert_eq!(update.stamp()?.size(), 4);

        let appended = update.append(4, b"two\n")?;
        assert_eq!(appended.identity(), original.identity());
        assert_eq!(appended.size(), 8);
        assert_eq!(update.stamp()?, appended);

        for length in [8, 9] {
            let error = expect_error(update.truncate(length));
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
        assert_eq!(update.stamp()?, appended);

        let truncated = update.truncate(4)?;
        assert_eq!(truncated.identity(), original.identity());
        assert_eq!(truncated.size(), 4);
        assert_eq!(update.stamp()?, truncated);
        drop(update);
        assert_eq!(dir.read(name, 64)?.as_deref(), Some(b"one\n".as_slice()));

        // Last-write metadata may settle when the last writer closes.
        let closed = dir.open_stream(name)?.stamp()?;
        assert_eq!(closed.identity(), truncated.identity());
        assert_eq!(closed.size(), truncated.size());
        let mut reopened = dir.open_update(name, closed)?;
        let empty = reopened.truncate(0)?;
        assert_eq!(empty.size(), 0);
        drop(reopened);
        let empty_stamp = read_stamp(&dir, name)?;
        assert_eq!(empty_stamp.size(), 0);
        let empty_update = dir.open_update(name, empty_stamp)?;
        assert_eq!(empty_update.stamp()?, empty_stamp);
        drop(empty_update);
        assert_eq!(dir.read(name, 64)?.as_deref(), Some(b"".as_slice()));
        Ok(())
    }

    #[test]
    fn refuses_shared_handles_conflicting_updates_and_stale_stamps() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new("data.bin");
        let original = create_file(&dir, name, b"original")?;
        let other = create_file(&dir, OsStr::new("other.bin"), b"other")?;
        let wrong = expect_error(dir.open_update(name, other));
        assert_eq!(wrong.kind(), io::ErrorKind::WouldBlock);

        let leaf = data_component(name)?;
        let reader = open_at(
            &dir.directory,
            &leaf,
            FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        let shared = expect_error(dir.open_update(name, original));
        assert_eq!(shared.kind(), io::ErrorKind::WouldBlock);
        drop(reader);

        let update = dir.open_update(name, original)?;
        let conflicting = expect_error(dir.open_update(name, original));
        assert_eq!(conflicting.kind(), io::ErrorKind::WouldBlock);
        let reader = open_at(
            &dir.directory,
            &leaf,
            FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        );
        assert_eq!(
            expect_error(reader).raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        drop(update);

        {
            let mut writer = dir.try_writer()?;
            writer.append_existing(name, b"original", b" more", 64)?;
        }
        let stale = expect_error(dir.open_update(name, original));
        assert_eq!(stale.kind(), io::ErrorKind::WouldBlock);
        let changed = read_stamp(&dir, name)?;
        assert_eq!(changed.size(), 13);
        let update = dir.open_update(name, changed)?;
        assert_eq!(update.stamp()?, changed);
        Ok(())
    }

    #[test]
    fn rejects_broad_acl_hard_links_and_extra_streams() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let sid = current_user_sid_text()?;
        let permissive = SecurityDescriptor::from_sddl(&format!(
            "O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FR;;;WD)"
        ))?;
        let broad_name = OsStr::new("broad.bin");
        let mut broad = open_at_with_security(
            &dir.directory,
            &data_component(broad_name)?,
            FILE_READ_DATA | FILE_WRITE_DATA,
            FILE_SHARE_READ,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            Some(&permissive),
        )?;
        broad.write_all(b"broad")?;
        let broad_stamp = file_stamp(&broad)?;
        drop(broad);
        assert_denied(dir.open_update(broad_name, broad_stamp));
        for reserved in ["owner", "OWNER", "NXA.LCK", "nxa.lck"] {
            assert_eq!(
                expect_error(dir.open_update(OsStr::new(reserved), broad_stamp)).kind(),
                io::ErrorKind::InvalidInput,
                "{reserved}"
            );
        }
        let long_valid = "a".repeat(255);
        assert_eq!(
            expect_error(dir.open_update(OsStr::new(&long_valid), broad_stamp)).kind(),
            io::ErrorKind::NotFound
        );
        let long_invalid = "a".repeat(256);
        assert_eq!(
            expect_error(dir.open_update(OsStr::new(&long_invalid), broad_stamp)).kind(),
            io::ErrorKind::InvalidInput
        );

        let linked_name = OsStr::new("linked.bin");
        let linked = create_file(&dir, linked_name, b"linked")?;
        let alias = fixture.0.join("private").join("alias.bin");
        fs::hard_link(fixture.0.join("private").join(linked_name), &alias)?;
        assert_denied(dir.open_update(linked_name, linked));
        fs::remove_file(alias)?;

        let ads_name = OsStr::new("streamed.bin");
        let streamed = create_file(&dir, ads_name, b"body")?;
        let security = SecurityDescriptor::current_user()?;
        let stream_component: Vec<u16> = "streamed.bin:hidden".encode_utf16().collect();
        let mut stream = open_at_with_security(
            &dir.directory,
            &stream_component,
            FILE_WRITE_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&security),
        )?;
        stream.write_all(b"ads")?;
        stream.sync_all()?;
        drop(stream);
        assert_denied(dir.open_update(ads_name, streamed));
        let bad_name = expect_error(dir.open_update(OsStr::new("streamed.bin:hidden"), streamed));
        assert_eq!(bad_name.kind(), io::ErrorKind::InvalidInput);
        Ok(())
    }

    #[test]
    fn open_update_pins_the_parent_and_ancestors_without_paths() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let root = fixture.private()?;
        let nested = root.open_child(OsStr::new("nested"))?;
        let name = OsStr::new("data.bin");
        let expected = {
            let mut writer = nested.try_writer()?;
            writer.create_new(name, b"a")?;
            drop(writer);
            read_stamp(&nested, name)?
        };
        let mut update = nested.open_update(name, expected)?;
        drop(nested);
        drop(root);
        let stamp = update.append(1, b"b")?;
        assert_eq!(stamp.size(), 2);
        drop(update);
        let reopened = PrivateDirectory::open_existing(&fixture.0, OsStr::new("private"))?
            .open_existing_child(OsStr::new("nested"))?;
        assert_eq!(reopened.read(name, 16)?.as_deref(), Some(b"ab".as_slice()));
        Ok(())
    }

    #[test]
    fn short_and_partial_writes_poison_only_after_failure() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new("log.bin");
        let initial = create_file(&dir, name, b"head")?;
        let mut update = dir.open_update(name, initial)?;
        update.io.faults.short_write = Some(2);
        let written = update.append(4, b"abcdefg")?;
        assert_eq!(written.size(), 11);
        assert_eq!(update.stamp()?, written);

        update.io.faults.short_write = Some(2);
        update.io.faults.write_error_after = Some(3);
        assert!(update.append(11, b"XYZ123").is_err());
        assert!(update.poisoned);

        update.io.faults.short_write = None;
        update.io.faults.write_error_after = None;
        let refused = expect_error(update.append(14, b"more"));
        assert_eq!(refused.kind(), io::ErrorKind::Other);
        let refused = expect_error(update.truncate(4));
        assert_eq!(refused.kind(), io::ErrorKind::Other);
        let observed = update.flush()?;
        assert_eq!(observed.size(), 14);
        assert_eq!(observed.identity(), initial.identity());
        assert_eq!(update.stamp()?, observed);
        assert!(update.append(14, b"more").is_err());
        drop(update);
        assert_eq!(
            dir.read(name, 64)?.as_deref(),
            Some(b"headabcdefgXYZ".as_slice())
        );

        let closed = dir.open_stream(name)?.stamp()?;
        assert_eq!(closed.identity(), observed.identity());
        let mut reopened = dir.open_update(name, closed)?;
        let grown = reopened.append(14, b"more")?;
        assert_eq!(grown.size(), 18);
        drop(reopened);
        assert_eq!(
            dir.read(name, 64)?.as_deref(),
            Some(b"headabcdefgXYZmore".as_slice())
        );
        Ok(())
    }

    #[test]
    fn flush_failures_poison_and_explicit_flush_observes_state() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new("flush.bin");
        let initial = create_file(&dir, name, b"abc")?;
        let mut update = dir.open_update(name, initial)?;
        assert_eq!(update.flush()?, initial);
        update.io.faults.flush_error = true;
        assert!(update.append(3, b"def").is_err());
        assert!(update.poisoned);
        update.io.faults.flush_error = false;
        let refused = expect_error(update.append(6, b"ghi"));
        assert_eq!(refused.kind(), io::ErrorKind::Other);
        let stamp = update.flush()?;
        assert_eq!(stamp.size(), 6);
        assert!(update.poisoned);
        assert!(update.append(6, b"ghi").is_err());
        drop(update);
        assert_eq!(dir.read(name, 64)?.as_deref(), Some(b"abcdef".as_slice()));

        let closed = dir.open_stream(name)?.stamp()?;
        assert_eq!(closed.identity(), stamp.identity());
        let mut reopened = dir.open_update(name, closed)?;
        reopened.io.faults.flush_error = true;
        assert!(reopened.flush().is_err());
        assert!(reopened.poisoned);
        reopened.io.faults.flush_error = false;
        let observed = reopened.flush()?;
        assert_eq!(observed.size(), 6);
        assert!(reopened.truncate(3).is_err());
        drop(reopened);
        Ok(())
    }

    #[test]
    fn flush_on_healthy_handle_does_not_adopt_unexpected_changes() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new("changed.bin");
        let initial = create_file(&dir, name, b"abc")?;
        let mut update = dir.open_update(name, initial)?;
        let appended = update.append(3, b"def")?;
        update.file.set_len(2)?;
        update.file.sync_all()?;
        let error = expect_error(update.flush());
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(update.stamp, appended);
        assert!(!update.poisoned);
        let error = expect_error(update.append(6, b"ghi"));
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(!update.poisoned);
        drop(update);
        Ok(())
    }

    #[test]
    fn updates_files_beyond_the_old_sixteen_mib_limit() -> io::Result<()> {
        const LIMIT: u64 = 16 * 1024 * 1024;
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new("large.jsonl");
        {
            let mut writer = dir.try_writer()?;
            writer.create_new(name, b"")?;
        }
        let leaf = data_component(name)?;
        {
            let file = open_at(
                &dir.directory,
                &leaf,
                FILE_GENERIC_WRITE | READ_CONTROL,
                0,
                FILE_OPEN,
                FILE_NON_DIRECTORY_FILE,
            )?;
            file.set_len(LIMIT + 1)?;
            file.sync_all()?;
        }
        let expected = read_stamp(&dir, name)?;
        assert_eq!(expected.size(), LIMIT + 1);
        let mut update = dir.open_update(name, expected)?;
        let grown = update.append(LIMIT + 1, b"tail\n")?;
        assert_eq!(grown.size(), LIMIT + 6);
        assert_eq!(update.stamp()?, grown);
        drop(update);

        let mut raw = open_at(
            &dir.directory,
            &leaf,
            FILE_READ_DATA | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        let mut tail = [0u8; 5];
        raw.seek(SeekFrom::Start(LIMIT + 1))?;
        raw.read_exact(&mut tail)?;
        assert_eq!(&tail, b"tail\n");
        drop(raw);

        let closed = dir.open_stream(name)?.stamp()?;
        assert_eq!(closed.identity(), grown.identity());
        assert_eq!(closed.size(), grown.size());
        let mut reopened = dir.open_update(name, closed)?;
        let shrunk = reopened.truncate(LIMIT + 1)?;
        assert_eq!(shrunk.size(), LIMIT + 1);
        drop(reopened);
        assert_eq!(read_stamp(&dir, name)?.size(), LIMIT + 1);
        Ok(())
    }
}
