//! Guarded removal of one existing private data file.

use std::ffi::OsStr;
use std::io;

use super::{PrivateDirectory, sharing_violation};
use crate::ntfs::FileStamp;
use crate::ntfs::create::disposition;

impl PrivateDirectory {
    /// Remove one existing private regular file after validating it and
    /// matching the complete `expected` stamp on one pinned handle.
    ///
    /// The leaf is opened relative to this directory handle without creating
    /// anything. The handle requests read and delete access with no sharing,
    /// so an existing data handle or a competing opener is reported as
    /// `WouldBlock`; missing entries are `NotFound` and reserved names are
    /// `InvalidInput`. The owner/DACL, unnamed-only stream layout, one live
    /// link and absence of the read-only attribute are checked on that handle.
    /// The full stamp, including identity, links, delete-pending state, size,
    /// attributes, last-write and change times, must equal `expected` before
    /// delete disposition is set. The name is never reopened, so disposition
    /// applies only to the validated object that was opened.
    ///
    /// The caller owns transaction coordination and any session or
    /// maintenance guard; this method acquires no writer lock. Disposition
    /// marks the handle's file object for deletion when its last handle
    /// closes. Existing metadata-only handles, kernel filters or mapped
    /// sections can defer or refuse that close, and success does not flush a
    /// directory entry or promise crash/power-loss durability of name removal.
    /// Logical removal is not secure erasure.
    pub fn retire_existing(&self, name: &OsStr, expected: FileStamp) -> io::Result<()> {
        let file = self.open_for_disposition(name, expected)?;
        disposition(&file)
            .map_err(|error| sharing_violation(error, "private NTFS retirement is busy"))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::fs::{self, OpenOptions};
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
        READ_CONTROL,
    };

    use super::super::{
        SecurityDescriptor, WRITER_LOCK, component, current_user_sid_text, data_component,
        verify_descriptor,
    };
    use super::*;
    use crate::ntfs::{file_stamp, open_at, open_at_with_security};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    const CHILD_FIXTURE: &str = "NXA_TEST_PRIVATE_RETIRE_CHILD";
    const CHILD_READY: &str = "private retire child held handle";
    const CROSS_PROCESS_TARGET: &str = "cross-process.bin";

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> io::Result<Self> {
            for _ in 0..32 {
                let path = std::env::temp_dir().join(format!(
                    "nxa-private-retire-{}-{}",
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
                eprintln!("private retire fixture cleanup failed: {error}");
            }
        }
    }

    struct RetireChild(Child);

    impl Drop for RetireChild {
        fn drop(&mut self) {
            if let Ok(None) = self.0.try_wait() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    fn names(path: &Path) -> io::Result<Vec<OsString>> {
        let mut names = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort_unstable();
        Ok(names)
    }

    fn create_file(dir: &PrivateDirectory, name: &OsStr, contents: &[u8]) -> io::Result<FileStamp> {
        let security = SecurityDescriptor::current_user()?;
        let mut file = open_at_with_security(
            &dir.directory,
            &component(name)?,
            FILE_WRITE_DATA | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            Some(&security),
        )?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        read_stamp(dir, name)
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

    fn expect_error<T>(result: io::Result<T>) -> io::Error {
        match result {
            Ok(_) => panic!("expected private retirement refusal"),
            Err(error) => error,
        }
    }

    fn assert_denied<T>(result: io::Result<T>) {
        let error = expect_error(result);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    }

    fn assert_busy<T>(result: io::Result<T>) {
        let error = expect_error(result);
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    }

    fn assert_invalid_input<T>(result: io::Result<T>) {
        let error = expect_error(result);
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
    }

    #[test]
    fn retires_existing_file_without_touching_guard_or_legacy_lock() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let private_path = fixture.0.join("private");
        let target = OsStr::new("target data.jsonl");
        let expected = create_file(&dir, target, b"payload")?;
        let sibling = OsStr::new("sibling.jsonl");
        create_file(&dir, sibling, b"keep")?;
        let guard_name = OsStr::new("session.lock");
        let guard = dir.try_guard(guard_name, true, true)?;

        dir.retire_existing(target, expected)?;
        assert!(!private_path.join(target).try_exists()?);
        assert!(dir.read(target, 16)?.is_none());
        assert_eq!(fs::read(private_path.join(sibling))?, b"keep");
        assert!(private_path.join(guard_name).try_exists()?);
        assert!(!private_path.join(WRITER_LOCK).try_exists()?);
        assert!(!private_path.join("owner").try_exists()?);

        drop(guard);
        assert_eq!(
            names(&private_path)?,
            vec![OsString::from(guard_name), OsString::from(sibling)]
        );

        let nested = dir.open_child(OsStr::new("nested"))?;
        let inner = OsStr::new("inner.jsonl");
        let inner_stamp = create_file(&nested, inner, b"inner")?;
        nested.retire_existing(inner, inner_stamp)?;
        assert!(names(&private_path.join("nested"))?.is_empty());
        Ok(())
    }

    #[test]
    fn sharing_conflicts_are_would_block_and_leave_the_file() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new("held.bin");
        let expected = create_file(&dir, name, b"contents")?;
        let path = fixture.0.join("private").join(name);

        let reader = open_at_with_security(
            &dir.directory,
            &component(name)?,
            FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
            None,
        )?;
        assert_busy(dir.retire_existing(name, expected));
        assert_eq!(fs::read(&path)?, b"contents");
        drop(reader);

        let no_delete = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        assert_busy(dir.retire_existing(name, expected));
        assert_eq!(fs::read(&path)?, b"contents");
        drop(no_delete);

        let shared = dir.open_stream(name)?;
        assert_busy(dir.retire_existing(name, expected));
        assert_eq!(fs::read(&path)?, b"contents");
        drop(shared);

        let update = dir.open_update(name, expected)?;
        assert_busy(dir.retire_existing(name, expected));
        assert_eq!(update.stamp()?, expected);
        drop(update);
        assert_eq!(fs::read(&path)?, b"contents");

        let standard = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&path)?;
        assert_busy(dir.retire_existing(name, expected));
        assert_eq!(fs::read(&path)?, b"contents");
        drop(standard);

        dir.retire_existing(name, expected)?;
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[test]
    fn cross_process_handle_conflict_is_would_block() -> io::Result<()> {
        if let Some(root) = std::env::var_os(CHILD_FIXTURE) {
            let root = PathBuf::from(root);
            if root.parent() != Some(std::env::temp_dir().as_path())
                || !root
                    .file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|name| name.starts_with("nxa-private-retire-"))
            {
                return Err(io::Error::other("invalid private retire fixture path"));
            }
            let target = root.join("private").join(CROSS_PROCESS_TARGET);
            let _held = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(&target)?;
            println!("{CHILD_READY}");
            io::stdout().flush()?;
            let _ = io::stdin().read_exact(&mut [0]);
            return Ok(());
        }

        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let name = OsStr::new(CROSS_PROCESS_TARGET);
        let expected = create_file(&dir, name, b"cross-process")?;
        let path = fixture.0.join("private").join(name);
        let mut child = RetireChild(
            Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "ntfs::private::retire::tests::cross_process_handle_conflict_is_would_block",
                    "--nocapture",
                ])
                .env(CHILD_FIXTURE, &fixture.0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let stdout = child.0.stdout.take().expect("child stdout is piped");
        let (send, ready) = mpsc::sync_channel(1);
        let log = std::thread::spawn(move || -> io::Result<()> {
            for line in BufReader::new(stdout).lines() {
                let line = line?;
                if line.ends_with(CHILD_READY) {
                    let _ = send.try_send(());
                }
            }
            Ok(())
        });
        ready
            .recv_timeout(Duration::from_secs(15))
            .map_err(|_| io::Error::other("private retire child never became ready"))?;

        assert_busy(dir.retire_existing(name, expected));
        assert_eq!(fs::read(&path)?, b"cross-process");
        assert!(child.0.try_wait()?.is_none(), "retire child exited early");
        child.0.kill()?;
        assert!(!child.0.wait()?.success());
        log.join().expect("retire child log thread")?;

        dir.retire_existing(name, expected)?;
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[test]
    fn stale_stamps_and_replaced_objects_are_refused() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let private_path = fixture.0.join("private");
        let name = OsStr::new("stale.bin");
        let path = private_path.join(name);
        let original = create_file(&dir, name, b"original")?;
        fs::write(&path, b"changed bytes")?;
        let changed = read_stamp(&dir, name)?;
        assert_ne!(original, changed);
        assert_busy(dir.retire_existing(name, original));
        assert_eq!(fs::read(&path)?, b"changed bytes");
        dir.retire_existing(name, changed)?;
        assert!(!path.try_exists()?);

        let replaced = OsStr::new("replaced.bin");
        let replaced_path = private_path.join(replaced);
        let moved_path = private_path.join("moved.bin");
        let old = create_file(&dir, replaced, b"old object")?;
        fs::rename(&replaced_path, &moved_path)?;
        let replacement = create_file(&dir, replaced, b"new object")?;
        assert_ne!(old.identity(), replacement.identity());
        assert_busy(dir.retire_existing(replaced, old));
        assert_eq!(fs::read(&replaced_path)?, b"new object");
        assert_eq!(fs::read(&moved_path)?, b"old object");
        dir.retire_existing(replaced, replacement)?;
        assert!(!replaced_path.try_exists()?);
        assert_eq!(fs::read(&moved_path)?, b"old object");

        let first = create_file(&dir, OsStr::new("first.bin"), b"first")?;
        let second = OsStr::new("second.bin");
        create_file(&dir, second, b"second")?;
        assert_busy(dir.retire_existing(second, first));
        assert_eq!(fs::read(private_path.join(second))?, b"second");
        Ok(())
    }

    #[test]
    fn rejects_hard_links_and_named_streams() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let private_path = fixture.0.join("private");
        let linked_name = OsStr::new("linked.bin");
        let linked_path = private_path.join(linked_name);
        let linked_stamp = create_file(&dir, linked_name, b"linked")?;
        let alias = private_path.join("alias.bin");
        fs::hard_link(&linked_path, &alias)?;
        assert_denied(dir.retire_existing(linked_name, linked_stamp));
        assert_denied(dir.retire_existing(OsStr::new("alias.bin"), linked_stamp));
        assert_eq!(fs::read(&linked_path)?, b"linked");
        assert_eq!(fs::read(&alias)?, b"linked");
        fs::remove_file(&alias)?;
        let fresh = read_stamp(&dir, linked_name)?;
        dir.retire_existing(linked_name, fresh)?;
        assert!(!linked_path.try_exists()?);

        let ads_name = OsStr::new("streamed.bin");
        let ads_path = private_path.join(ads_name);
        create_file(&dir, ads_name, b"body")?;
        let security = SecurityDescriptor::current_user()?;
        let stream_component: Vec<u16> = "streamed.bin:hidden".encode_utf16().collect();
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
        let ads_stamp = read_stamp(&dir, ads_name)?;
        assert_denied(dir.retire_existing(ads_name, ads_stamp));
        assert_eq!(fs::read(&ads_path)?, b"body");
        let mut hidden = open_at(
            &dir.directory,
            &stream_component,
            FILE_READ_DATA | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        let mut bytes = Vec::new();
        hidden.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"hidden");
        drop(hidden);
        assert_invalid_input(dir.retire_existing(OsStr::new("streamed.bin:hidden"), ads_stamp));
        Ok(())
    }

    #[test]
    fn rejects_broad_acl_and_read_only_files() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let private_path = fixture.0.join("private");
        let sid = current_user_sid_text()?;
        let permissive = SecurityDescriptor::from_sddl(&format!(
            "O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FR;;;WD)"
        ))?;
        let broad_name = OsStr::new("broad.bin");
        let broad_path = private_path.join(broad_name);
        let mut broad = open_at_with_security(
            &dir.directory,
            &component(broad_name)?,
            FILE_WRITE_DATA | READ_CONTROL,
            FILE_SHARE_READ,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            Some(&permissive),
        )?;
        broad.write_all(b"broad")?;
        broad.sync_all()?;
        let broad_stamp = file_stamp(&broad)?;
        drop(broad);
        assert_denied(dir.retire_existing(broad_name, broad_stamp));
        assert_eq!(fs::read(&broad_path)?, b"broad");

        let readonly_name = OsStr::new("readonly.bin");
        let readonly_path = private_path.join(readonly_name);
        create_file(&dir, readonly_name, b"readonly")?;
        let original = fs::metadata(&readonly_path)?.permissions();
        let mut permissions = original.clone();
        assert!(!permissions.readonly());
        permissions.set_readonly(true);
        fs::set_permissions(&readonly_path, permissions)?;
        assert!(fs::metadata(&readonly_path)?.permissions().readonly());
        let readonly_stamp = read_stamp(&dir, readonly_name)?;
        assert_denied(dir.retire_existing(readonly_name, readonly_stamp));
        assert_eq!(fs::read(&readonly_path)?, b"readonly");
        assert!(readonly_path.try_exists()?);

        fs::set_permissions(&readonly_path, original)?;
        let cleared = read_stamp(&dir, readonly_name)?;
        assert_ne!(readonly_stamp, cleared);
        dir.retire_existing(readonly_name, cleared)?;
        assert!(!readonly_path.try_exists()?);
        Ok(())
    }

    #[test]
    fn reserved_malformed_and_missing_names_are_refused_without_creating() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let private_path = fixture.0.join("private");
        let valid = OsStr::new("valid.bin");
        let valid_stamp = create_file(&dir, valid, b"valid")?;
        for name in [
            "",
            ".",
            "..",
            r"..\escape",
            r"nested\file",
            "file:stream",
            "file::$DATA",
            "owner",
            "OWNER",
            "NXA.LCK",
            "nxa.lck",
            "trailing.",
            "trailing ",
            "CON",
            "aux.txt",
            "COM1",
            "nul .txt",
            "foo\0bar",
        ] {
            assert_invalid_input(dir.retire_existing(OsStr::new(name), valid_stamp));
        }
        for name in ["N0000001.NXA", "n0000001.nxa"] {
            assert_denied(dir.retire_existing(OsStr::new(name), valid_stamp));
        }
        let long_valid = "a".repeat(255);
        let missing = expect_error(dir.retire_existing(OsStr::new(&long_valid), valid_stamp));
        assert_eq!(missing.kind(), io::ErrorKind::NotFound, "{missing}");
        let long_invalid = "a".repeat(256);
        assert_invalid_input(dir.retire_existing(OsStr::new(&long_invalid), valid_stamp));
        let missing = expect_error(dir.retire_existing(OsStr::new("missing.bin"), valid_stamp));
        assert_eq!(missing.kind(), io::ErrorKind::NotFound, "{missing}");
        assert_eq!(names(&private_path)?, vec![OsString::from(valid)]);
        assert_eq!(fs::read(private_path.join(valid))?, b"valid");
        assert!(!private_path.join("missing.bin").try_exists()?);
        assert!(!private_path.join(WRITER_LOCK).try_exists()?);
        assert!(!private_path.join("owner").try_exists()?);

        for reserved in ["owner", WRITER_LOCK] {
            let reserved_path = private_path.join(reserved);
            let security = SecurityDescriptor::current_user()?;
            let mut file = open_at_with_security(
                &dir.directory,
                &component(OsStr::new(reserved))?,
                FILE_WRITE_DATA | READ_CONTROL,
                FILE_SHARE_READ,
                FILE_CREATE,
                FILE_NON_DIRECTORY_FILE,
                Some(&security),
            )?;
            file.write_all(b"reserved")?;
            drop(file);
            assert_invalid_input(dir.retire_existing(OsStr::new(reserved), valid_stamp));
            assert_eq!(fs::read(&reserved_path)?, b"reserved");
            fs::remove_file(&reserved_path)?;
        }
        assert_eq!(names(&private_path)?, vec![OsString::from(valid)]);
        Ok(())
    }

    #[test]
    fn rejects_directories_and_reparse_points_without_touching_targets() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let private_path = fixture.0.join("private");
        let stamp = create_file(&dir, OsStr::new("valid.bin"), b"valid")?;
        let folder = dir.open_child(OsStr::new("folder"))?;
        assert!(dir.retire_existing(OsStr::new("folder"), stamp).is_err());
        assert!(private_path.join("folder").is_dir());
        drop(folder);

        let outside = fixture.0.join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("sentinel"), b"outside")?;
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("SystemRoot unavailable"))?;
        let result = Command::new(system_root.join(r"System32\cmd.exe"))
            .args(["/d", "/c", "mklink", "/j", "junction", r"..\outside"])
            .current_dir(&private_path)
            .output()?;
        assert!(result.status.success(), "junction fixture creation failed");
        assert!(dir.retire_existing(OsStr::new("junction"), stamp).is_err());
        assert!(private_path.join("junction").try_exists()?);
        assert_eq!(fs::read(outside.join("sentinel"))?, b"outside");
        fs::remove_dir(private_path.join("junction"))?;
        Ok(())
    }
}
