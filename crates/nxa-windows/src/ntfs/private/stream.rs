//! Verified, positioned reads of one existing private NTFS file.
//!
//! A stream pins the opened data object and its validated directory handles.
//! It never reopens names, exposes a sequential cursor or grants write access.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;
use std::sync::{Arc, Mutex, MutexGuard};

use windows_sys::Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN};
use windows_sys::Win32::Storage::FileSystem::{FILE_READ_DATA, FILE_SHARE_READ, READ_CONTROL};

use crate::ntfs::{FileStamp, file_stamp, open_at};

use super::{
    PrivateDirectory, SecurityDescriptor, data_component, not_private, sharing_violation,
    verify_descriptor, verify_unnamed_data_stream,
};

/// A read-only private file with stable identity and positioned reads.
///
/// Opening shares read access only, so independent readers coexist while an
/// active writer is refused. The retained handles pin the file and its bound
/// directory chain. Each read revalidates the private access policy and the
/// stamp captured at open. Positioned operations are serialized per handle
/// because Win32 updates the underlying file position even with an offset;
/// no caller-visible cursor is exposed.
pub struct PrivateStream {
    file: File,
    directories: Vec<File>,
    _base: Arc<[File]>,
    stamp: FileStamp,
    lock: Mutex<()>,
}

impl PrivateDirectory {
    /// Open an existing regular private file for positioned reads without
    /// creating, replacing or writing it. Only the unnamed data stream of a
    /// literal child name is accepted; missing entries return `NotFound` and
    /// an active writer returns `WouldBlock`.
    pub fn open_stream(&self, name: &OsStr) -> io::Result<PrivateStream> {
        let name = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        let file = open_at(
            &self.directory,
            &name,
            FILE_READ_DATA | READ_CONTROL,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )
        .map_err(|error| sharing_violation(error, "private NTFS stream is busy"))?;
        verify_descriptor(&file, &security)?;
        verify_unnamed_data_stream(&file)?;
        let stamp = file_stamp(&file)?;
        if !stamp.has_single_link() {
            return Err(not_private());
        }
        let directories = self.child_ancestors()?;
        let base = Arc::clone(&self.base);
        verify_descriptor(&file, &security)?;
        verify_descriptor(&self.directory, &security)?;
        if file_stamp(&file)? != stamp {
            return Err(not_private());
        }
        Ok(PrivateStream {
            file,
            directories,
            _base: base,
            stamp,
            lock: Mutex::new(()),
        })
    }
}

impl PrivateStream {
    /// Read a fresh validated stamp from the pinned handle instead of
    /// reopening the path. A stale stamp causes `read_at` to fail.
    pub fn stamp(&self) -> io::Result<FileStamp> {
        let _guard = self.guard();
        let security = SecurityDescriptor::current_user()?;
        self.observe(&security)
    }

    /// Read at most `buf.len()` bytes starting at `offset` without a shared
    /// sequential cursor. Reads are bounded by the stamp captured at open.
    ///
    /// Returns the number of bytes read: `0` at or past the stamped end or
    /// for an empty buffer, and a short count at the end or when the single
    /// Win32 positioned call is capped at `u32::MAX` bytes. Callers advance by
    /// the returned count and retry after a short read. An offset or range
    /// that does not fit a Windows file offset returns `InvalidInput`.
    pub fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        let requested = u64::try_from(buf.len()).map_err(|_| invalid_range())?;
        offset.checked_add(requested).ok_or_else(invalid_range)?;
        if offset > i64::MAX as u64 {
            return Err(invalid_range());
        }
        let _guard = self.guard();
        let security = SecurityDescriptor::current_user()?;
        self.validate_pinned(&security)?;
        if buf.is_empty() || offset >= self.stamp.size() {
            return Ok(0);
        }
        let available = self.stamp.size() - offset;
        let bounded = requested.min(available);
        let length = usize::try_from(bounded).map_err(|_| invalid_range())?;
        let length = length.min(u32::MAX as usize);
        if length == 0 {
            return Ok(0);
        }
        let read = self.file.seek_read(&mut buf[..length], offset)?;
        if read > length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "private NTFS stream read exceeded its requested bound",
            ));
        }
        self.validate_pinned(&security)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "private NTFS stream ended before its verified length",
            ));
        }
        Ok(read)
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        // The mutex only serializes positioned operations; no data invariant
        // depends on it, so ignore poisoning from an unrelated panicking caller.
        self.lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn pinned_directory(&self) -> &File {
        self.directories
            .last()
            .expect("private stream retains its directory handle")
    }

    fn observe(&self, security: &SecurityDescriptor) -> io::Result<FileStamp> {
        let directory = self.pinned_directory();
        verify_descriptor(&self.file, security)?;
        verify_descriptor(directory, security)?;
        let stamp = file_stamp(&self.file)?;
        if !stamp.has_single_link() {
            return Err(not_private());
        }
        verify_descriptor(&self.file, security)?;
        verify_descriptor(directory, security)?;
        if file_stamp(&self.file)? != stamp {
            return Err(not_private());
        }
        Ok(stamp)
    }

    fn validate_pinned(&self, security: &SecurityDescriptor) -> io::Result<()> {
        let directory = self.pinned_directory();
        verify_descriptor(&self.file, security)?;
        verify_descriptor(directory, security)?;
        let stamp = file_stamp(&self.file)?;
        if !stamp.has_single_link() || stamp != self.stamp {
            return Err(not_private());
        }
        Ok(())
    }
}

fn invalid_range() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "private NTFS stream offset or length is out of range",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntfs::open_at_with_security;
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    use windows_sys::Wdk::Storage::FileSystem::{FILE_CREATE, FILE_OPEN_IF};
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_WRITE, FILE_WRITE_DATA};

    use super::super::{component, current_user_sid_text};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> io::Result<Self> {
            for _ in 0..32 {
                let path = std::env::temp_dir().join(format!(
                    "nxa-stream-{}-{}",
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
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("private stream fixture cleanup failed: {error}");
            }
        }
    }

    fn private_dir(fixture: &Fixture) -> io::Result<PrivateDirectory> {
        PrivateDirectory::open_or_create(&fixture.0, OsStr::new("private"))
    }

    fn create_file(dir: &PrivateDirectory, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
        let mut writer = dir.try_writer()?;
        writer.create_new(name, bytes)
    }

    fn assert_denied<T>(result: io::Result<T>) {
        let error = result.err().expect("expected private storage refusal");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    }

    fn system_root() -> io::Result<PathBuf> {
        std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("SystemRoot unavailable"))
    }

    #[test]
    fn open_stream_requires_an_existing_private_file_without_creating() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        let name = OsStr::new("events.jsonl");
        assert_eq!(
            dir.open_stream(name)
                .err()
                .expect("missing private file")
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(!fixture.0.join("private").join(name).try_exists()?);
        assert_eq!(fs::read_dir(fixture.0.join("private"))?.count(), 0);

        let bytes = b"synthetic private bytes";
        create_file(&dir, name, bytes)?;
        let stream = dir.open_stream(name)?;
        let stamp = stream.stamp()?;
        assert_eq!(stamp.size(), bytes.len() as u64);
        assert!(stamp.has_single_link());
        assert_eq!(stamp.identity(), stream.stamp()?.identity());
        Ok(())
    }

    #[test]
    fn malformed_protected_and_ads_names_are_refused_without_creating() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        for name in [
            "",
            ".",
            "..",
            r"..\escape",
            r"nested\file.jsonl",
            "file:stream",
            "file::$DATA",
            "NXA.LCK",
            "nxa.lck",
            "owner",
            "OWNER",
            "trailing.",
            "trailing ",
            "CON",
            "aux.txt",
        ] {
            let error = dir
                .open_stream(OsStr::new(name))
                .err()
                .expect("malformed private name");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
        for name in ["N0000001.NXA", "n0000001.nxa"] {
            assert_denied(dir.open_stream(OsStr::new(name)));
        }
        let long_valid = "a".repeat(255);
        let error = dir
            .open_stream(OsStr::new(&long_valid))
            .err()
            .expect("missing long private name");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        let long = "a".repeat(256);
        let error = dir
            .open_stream(OsStr::new(&long))
            .err()
            .expect("oversized private name");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read_dir(fixture.0.join("private"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn named_streams_are_refused_and_empty_files_are_accepted() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        let empty = OsStr::new("empty.jsonl");
        create_file(&dir, empty, b"")?;
        let stream = dir.open_stream(empty)?;
        assert_eq!(stream.stamp()?.size(), 0);
        let mut buf = [0u8; 1];
        assert_eq!(stream.read_at(&mut buf, 0)?, 0);
        drop(stream);

        let ads = OsStr::new("ads.jsonl");
        create_file(&dir, ads, b"body")?;
        let security = SecurityDescriptor::current_user()?;
        let stream_component: Vec<u16> = "ads.jsonl:hidden".encode_utf16().collect();
        let mut named = open_at_with_security(
            &dir.directory,
            &stream_component,
            FILE_WRITE_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&security),
        )?;
        named.write_all(b"hidden")?;
        named.sync_all()?;
        drop(named);
        assert_denied(dir.open_stream(ads));
        assert_eq!(fs::read(fixture.0.join("private").join(ads))?, b"body");
        Ok(())
    }

    #[test]
    fn refuses_broad_acl_hard_link_directory_and_junction_entries() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        let private_path = fixture.0.join("private");
        let sid = current_user_sid_text()?;
        let permissive = SecurityDescriptor::from_sddl(&format!(
            "O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FR;;;WD)"
        ))?;
        let broad_name = OsStr::new("broad.jsonl");
        let mut broad = open_at_with_security(
            &dir.directory,
            &component(broad_name)?,
            FILE_WRITE_DATA,
            FILE_SHARE_READ,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            Some(&permissive),
        )?;
        broad.write_all(b"broad bytes")?;
        drop(broad);
        assert_denied(dir.open_stream(broad_name));
        assert_eq!(fs::read(private_path.join(broad_name))?, b"broad bytes");

        let log = OsStr::new("log.jsonl");
        create_file(&dir, log, b"linked bytes")?;
        let alias = private_path.join("alias.jsonl");
        fs::hard_link(private_path.join(log), &alias)?;
        assert_denied(dir.open_stream(log));
        assert_denied(dir.open_stream(OsStr::new("alias.jsonl")));
        fs::remove_file(&alias)?;
        drop(dir.open_stream(log)?);

        let folder = dir.open_child(OsStr::new("folder"))?;
        drop(folder);
        assert!(dir.open_stream(OsStr::new("folder")).is_err());
        assert!(private_path.join("folder").is_dir());

        let outside = fixture.0.join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("sentinel"), b"outside bytes")?;
        let status = Command::new(system_root()?.join(r"System32\cmd.exe"))
            .args(["/d", "/c", "mklink", "/j", "junction", r"..\outside"])
            .current_dir(&private_path)
            .status()?;
        assert!(status.success(), "junction fixture creation failed");
        assert!(dir.open_stream(OsStr::new("junction")).is_err());
        assert_eq!(fs::read(outside.join("sentinel"))?, b"outside bytes");
        fs::remove_dir(private_path.join("junction"))?;
        Ok(())
    }

    #[test]
    fn nested_streams_and_retries_preserve_independent_positions() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        let name = OsStr::new("events.jsonl");
        let bytes: Vec<u8> = (0..=127u8).collect();
        create_file(&dir, name, &bytes)?;
        let nested = dir.open_child(OsStr::new("nested"))?;
        let inner_name = OsStr::new("inner data.jsonl");
        create_file(&nested, inner_name, &bytes)?;

        let first = dir.open_stream(name)?;
        let second = dir.open_stream(name)?;
        let inner = nested.open_stream(inner_name)?;
        drop(nested);
        assert_eq!(first.stamp()?, second.stamp()?);

        let mut buf = [0u8; 8];
        assert_eq!(second.read_at(&mut buf, 0)?, 8);
        assert_eq!(&buf, &bytes[..8]);
        assert_eq!(first.read_at(&mut buf, 16)?, 8);
        assert_eq!(&buf, &bytes[16..24]);
        assert_eq!(first.read_at(&mut buf, 0)?, 8);
        assert_eq!(&buf, &bytes[..8]);

        let mut folded = Vec::new();
        let mut retry = [0u8; 3];
        let mut pos = 0usize;
        while pos < bytes.len() {
            let length = (bytes.len() - pos).min(7);
            let mut chunk = [0u8; 7];
            let read = first.read_at(&mut chunk[..length], pos as u64)?;
            assert_eq!(read, length);
            folded.extend_from_slice(&chunk[..read]);
            let retry_offset = (bytes.len() - retry.len()) as u64;
            assert_eq!(second.read_at(&mut retry, retry_offset)?, retry.len());
            assert_eq!(&retry, &bytes[bytes.len() - retry.len()..]);
            pos += read;
        }
        assert_eq!(folded, bytes);

        let private_path = fixture.0.join("private");
        drop(dir);
        assert!(fs::rename(&private_path, fixture.0.join("moved")).is_err());
        assert_eq!(inner.read_at(&mut buf, 0)?, 8);
        assert_eq!(&buf, &bytes[..8]);
        assert_eq!(first.stamp()?, second.stamp()?);
        Ok(())
    }

    #[test]
    fn concurrent_positioned_reads_do_not_share_a_cursor() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        let name = OsStr::new("parallel.jsonl");
        let bytes: Vec<u8> = (0u8..=255).collect();
        create_file(&dir, name, &bytes)?;
        let stream = dir.open_stream(name)?;
        let computed: Vec<usize> = (0..bytes.len()).step_by(16).collect();
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for start in &computed {
                let stream = &stream;
                let bytes = &bytes;
                let start = *start;
                handles.push(scope.spawn(move || -> io::Result<()> {
                    let mut buf = [0u8; 16];
                    for _ in 0..16 {
                        let offset = start;
                        let expected = bytes[offset..offset + 16].to_vec();
                        let read = stream.read_at(&mut buf, offset as u64)?;
                        assert_eq!(read, 16);
                        assert_eq!(&buf[..read], expected.as_slice());
                        let retry = stream.read_at(&mut buf[..4], 0)?;
                        assert_eq!(retry, 4);
                        assert_eq!(&buf[..retry], &bytes[..4]);
                    }
                    Ok(())
                }));
            }
            for handle in handles {
                handle.join().expect("stream reader thread")?;
            }
            Ok::<_, io::Error>(())
        })?;
        assert_eq!(stream.stamp()?.size(), bytes.len() as u64);
        Ok(())
    }

    #[test]
    fn read_at_bounds_short_reads_empty_ranges_and_overflow() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        let name = OsStr::new("short.jsonl");
        let bytes = b"0123456789";
        create_file(&dir, name, bytes)?;
        let stream = dir.open_stream(name)?;
        assert_eq!(stream.stamp()?.size(), bytes.len() as u64);

        let mut tail = [0xA5u8; 8];
        assert_eq!(stream.read_at(&mut tail, 6)?, 4);
        assert_eq!(&tail[..4], b"6789");
        assert_eq!(&tail[4..], &[0xA5; 4]);

        let mut collected = vec![0xA5u8; bytes.len()];
        let mut pos = 0u64;
        while (pos as usize) < bytes.len() {
            let read = stream.read_at(&mut collected[pos as usize..], pos)?;
            assert!(read > 0);
            pos += read as u64;
        }
        assert_eq!(collected, bytes);

        let mut untouched = [0x5Au8; 4];
        for offset in [bytes.len() as u64, bytes.len() as u64 + 1, i64::MAX as u64] {
            assert_eq!(stream.read_at(&mut untouched, offset)?, 0);
            assert_eq!(untouched, [0x5A; 4]);
        }
        assert_eq!(stream.read_at(&mut [], 0)?, 0);
        assert_eq!(stream.read_at(&mut [], i64::MAX as u64)?, 0);

        for offset in [u64::MAX, u64::MAX - 1, (i64::MAX as u64) + 1] {
            let error = stream.read_at(&mut [0u8; 2], offset).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{offset}");
        }
        assert_eq!(
            stream.read_at(&mut [0u8; 1], u64::MAX).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(stream.read_at(&mut [0u8; 2], i64::MAX as u64)?, 0);
        let mut retry = [0u8; 3];
        assert_eq!(stream.read_at(&mut retry, 0)?, 3);
        assert_eq!(&retry, b"012");
        Ok(())
    }

    #[test]
    fn shared_readers_block_writers_and_mutation_changes_reopened_stamp() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = private_dir(&fixture)?;
        let name = OsStr::new("stable.jsonl");
        let original_bytes = b"first\nsecond\n";
        create_file(&dir, name, original_bytes)?;
        let path = fixture.0.join("private").join(name);

        let writer = fs::OpenOptions::new().write(true).open(&path)?;
        let busy = dir
            .open_stream(name)
            .err()
            .expect("stream must reject active writer");
        assert_eq!(busy.kind(), io::ErrorKind::WouldBlock, "{busy}");
        drop(writer);

        let first = dir.open_stream(name)?;
        let second = dir.open_stream(name)?;
        let original = first.stamp()?;
        assert_eq!(second.stamp()?, original);

        let writer = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect_err("active writer");
        assert_eq!(writer.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
        let mut guard = dir.try_writer()?;
        let append = guard
            .append_existing(name, original_bytes, b"third\n", 64)
            .unwrap_err();
        assert_eq!(append.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
        drop(guard);
        assert!(fs::rename(&path, fixture.0.join("private").join("moved.jsonl")).is_err());
        assert!(fs::remove_file(&path).is_err());
        assert_eq!(fs::read(&path)?, original_bytes);

        let mut buf = [0u8; 13];
        assert_eq!(first.read_at(&mut buf, 0)?, 13);
        assert_eq!(&buf, original_bytes);
        assert_eq!(second.read_at(&mut buf, 6)?, 7);
        assert_eq!(&buf[..7], b"second\n");
        assert_eq!(first.stamp()?, original);
        assert_eq!(second.stamp()?, original);

        drop(first);
        let writer = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect_err("remaining reader");
        assert_eq!(writer.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
        drop(second);

        let changed_bytes = b"changed\ncontent\n";
        fs::write(&path, changed_bytes)?;
        let reopened = dir.open_stream(name)?;
        let changed = reopened.stamp()?;
        assert_eq!(changed.identity(), original.identity());
        assert_ne!(changed, original);
        assert_eq!(changed.size(), changed_bytes.len() as u64);
        let mut after = [0u8; 16];
        assert_eq!(reopened.read_at(&mut after, 0)?, changed_bytes.len());
        assert_eq!(&after, changed_bytes);
        Ok(())
    }
}
