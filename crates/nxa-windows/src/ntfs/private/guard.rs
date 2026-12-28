//! Named private reader/writer guards independent of the legacy writer lock.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::sync::Arc;

use windows_sys::Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_DATA, FILE_SHARE_READ, FILE_WRITE_DATA, READ_CONTROL,
};

use super::{
    PrivateDirectory, SecurityDescriptor, data_component, not_private, sharing_violation,
    verify_descriptor, verify_unnamed_data_stream,
};
use crate::ntfs::{file_stamp, open_at_with_security};

/// A live reader/writer guard for one named private entry.
///
/// Closing the guard releases ownership without removing or replacing the
/// empty guard file. The guard retains the private directory and its pinned
/// ancestry so the path cannot be swapped while it is held.
pub struct PrivateGuard {
    _lock: File,
    _directory: File,
    _ancestors: Vec<File>,
    _base: Arc<[File]>,
}

impl PrivateDirectory {
    /// Try to acquire a named guard without waiting.
    ///
    /// A shared guard requests read access with read sharing, so other shared
    /// guards may open the same name across processes while write, delete and
    /// exclusive opens fail with `WouldBlock`. An exclusive guard requests
    /// read/write access with no sharing, so every other guard or data open
    /// fails with `WouldBlock`. `create` permits creating the empty private
    /// guard file; when false, a missing entry is reported as `NotFound` and
    /// nothing is created. Other failures, including access failures, are
    /// returned unchanged.
    pub fn try_guard(
        &self,
        name: &OsStr,
        exclusive: bool,
        create: bool,
    ) -> io::Result<PrivateGuard> {
        let leaf = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;

        let directory = self.directory.try_clone()?;
        let ancestors = self
            .ancestors
            .iter()
            .map(File::try_clone)
            .collect::<io::Result<Vec<_>>>()?;
        let base = Arc::clone(&self.base);

        let (access, share) = if exclusive {
            // Data access with no sharing also blocks delete and replacement.
            (FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL, 0)
        } else {
            // Shared readers may only coexist with other read-only openers.
            (FILE_READ_DATA | READ_CONTROL, FILE_SHARE_READ)
        };
        let disposition = if create { FILE_OPEN_IF } else { FILE_OPEN };
        let creation_security = create.then_some(&security);
        let lock = open_at_with_security(
            &directory,
            &leaf,
            access,
            share,
            disposition,
            FILE_NON_DIRECTORY_FILE,
            creation_security,
        )
        .map_err(|error| sharing_violation(error, "private NTFS guard is busy"))?;

        verify_descriptor(&lock, &security)?;
        verify_descriptor(&directory, &security)?;
        verify_unnamed_data_stream(&lock)?;
        let stamp = file_stamp(&lock)?;
        if !stamp.has_single_link() || stamp.size != 0 {
            return Err(not_private());
        }
        Ok(PrivateGuard {
            _lock: lock,
            _directory: directory,
            _ancestors: ancestors,
            _base: base,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA, READ_CONTROL,
    };

    use super::super::{
        PrivateDirectory, SecurityDescriptor, WRITER_LOCK, component, current_user_sid_text,
    };
    use crate::ntfs::{file_stamp, open_at_with_security};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    const GUARD: &str = "session.lock";
    const CHILD_FIXTURE: &str = "NXA_TEST_PRIVATE_GUARD_CHILD";
    const CHILD_MODE: &str = "NXA_TEST_PRIVATE_GUARD_MODE";
    const CHILD_READY: &str = "private guard child acquired lock";

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> io::Result<Self> {
            for _ in 0..32 {
                let path = std::env::temp_dir().join(format!(
                    "nxa-private-guard-{}-{}",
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
                eprintln!("private guard fixture cleanup failed: {error}");
            }
        }
    }

    struct GuardChild(Child);

    impl Drop for GuardChild {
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

    fn permissive() -> io::Result<SecurityDescriptor> {
        let sid = current_user_sid_text()?;
        // Give Everyone read access only to these disposable synthetic fixtures.
        SecurityDescriptor::from_sddl(&format!("O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FR;;;WD)"))
    }

    fn assert_busy<T>(result: io::Result<T>) {
        let error = result.err().expect("expected guard contention refusal");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    }

    fn assert_denied<T>(result: io::Result<T>) {
        let error = result.err().expect("expected private guard refusal");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    }

    fn assert_invalid_input<T>(result: io::Result<T>) {
        let error = result.err().expect("expected invalid private guard name");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
    }

    #[test]
    fn shared_guards_coexist_and_exclusive_guards_contend() -> io::Result<()> {
        let temp = Fixture::new()?;
        let dir = PrivateDirectory::open_or_create(&temp.0, OsStr::new("private"))?;
        let alias = PrivateDirectory::open_existing(&temp.0, OsStr::new("Private"))?;
        let name = OsStr::new(GUARD);

        let first = dir.try_guard(name, false, true)?;
        let lock_id = file_stamp(&first._lock)?.identity();
        assert_eq!(fs::metadata(temp.0.join("private").join(GUARD))?.len(), 0);
        let second = alias.try_guard(name, false, false)?;
        assert_eq!(file_stamp(&second._lock)?.identity(), lock_id);

        assert_busy(dir.try_guard(name, true, false));
        assert_busy(alias.try_guard(name, true, true));
        drop(second);
        assert_busy(alias.try_guard(name, true, false));
        drop(first);

        let exclusive = dir.try_guard(name, true, false)?;
        assert_eq!(file_stamp(&exclusive._lock)?.identity(), lock_id);
        assert_busy(alias.try_guard(name, false, false));
        assert_busy(alias.try_guard(name, true, false));
        drop(exclusive);

        let next = alias.try_guard(name, false, false)?;
        assert_eq!(file_stamp(&next._lock)?.identity(), lock_id);
        drop(next);

        let entries = names(&temp.0.join("private"))?;
        assert_eq!(entries, vec![OsString::from(GUARD)]);
        assert!(!temp.0.join("private").join(WRITER_LOCK).try_exists()?);
        assert!(!temp.0.join("private").join("owner").try_exists()?);
        Ok(())
    }

    #[test]
    fn no_create_inspection_leaves_missing_guards_absent() -> io::Result<()> {
        let temp = Fixture::new()?;
        let dir = PrivateDirectory::open_or_create(&temp.0, OsStr::new("private"))?;
        let path = temp.0.join("private");
        let name = OsStr::new("inspect.lock");

        for exclusive in [false, true] {
            let error = dir
                .try_guard(name, exclusive, false)
                .err()
                .expect("missing guard");
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
            assert!(!path.join(name).try_exists()?);
            assert!(names(&path)?.is_empty());
        }

        let guard = dir.try_guard(name, false, true)?;
        drop(guard);
        let inspected = dir.try_guard(name, false, false)?;
        assert_eq!(fs::metadata(path.join(name))?.len(), 0);
        drop(inspected);
        let exclusive = dir.try_guard(name, true, false)?;
        drop(exclusive);
        assert_eq!(names(&path)?, vec![OsString::from("inspect.lock")]);
        Ok(())
    }

    #[test]
    fn distinct_sessions_have_independent_guards() -> io::Result<()> {
        let temp = Fixture::new()?;
        let dir = PrivateDirectory::open_or_create(&temp.0, OsStr::new("private"))?;
        let lease = OsStr::new("lease.lock");
        let first = dir.try_guard(OsStr::new("session-a.lock"), true, true)?;
        let second = dir.try_guard(OsStr::new("session-b.lock"), true, true)?;

        let child_a = dir.open_child(OsStr::new("session-a"))?;
        let child_b = dir.open_child(OsStr::new("session-b"))?;
        let child_guard_a = child_a.try_guard(lease, true, true)?;
        let child_guard_b = child_b.try_guard(lease, true, true)?;
        assert_busy(child_a.try_guard(lease, false, false));
        assert_busy(child_b.try_guard(lease, false, false));

        drop(child_guard_a);
        let reopened_a = child_a.try_guard(lease, false, false)?;
        assert_busy(child_b.try_guard(lease, false, false));
        drop(reopened_a);

        assert_busy(dir.try_guard(OsStr::new("session-a.lock"), false, false));
        drop(first);
        let shared_a = dir.try_guard(OsStr::new("session-a.lock"), false, false)?;
        assert_busy(dir.try_guard(OsStr::new("session-b.lock"), false, false));

        drop((shared_a, second, child_guard_b, child_a, child_b));
        Ok(())
    }

    #[test]
    fn sharing_violation_from_another_handle_is_would_block() -> io::Result<()> {
        let temp = Fixture::new()?;
        let dir = PrivateDirectory::open_or_create(&temp.0, OsStr::new("private"))?;
        let name = OsStr::new("busy.lock");
        drop(dir.try_guard(name, true, true)?);
        let held = open_at_with_security(
            &dir.directory,
            &component(name)?,
            FILE_READ_DATA,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
            None,
        )?;
        assert_busy(dir.try_guard(name, false, false));
        assert_busy(dir.try_guard(name, true, false));
        assert_busy(dir.try_guard(name, false, true));
        drop(held);
        let guard = dir.try_guard(name, true, false)?;
        drop(guard);
        Ok(())
    }

    #[test]
    fn guard_validates_names_contents_links_acl_and_reparse() -> io::Result<()> {
        let temp = Fixture::new()?;
        let dir = PrivateDirectory::open_or_create(&temp.0, OsStr::new("private"))?;
        let path = temp.0.join("private");

        for name in [
            WRITER_LOCK,
            "owner",
            "OWNER",
            "lease.lock:stream",
            r"..\escape.lock",
        ] {
            assert_invalid_input(dir.try_guard(OsStr::new(name), false, true));
        }
        assert_denied(dir.try_guard(OsStr::new("N0000001.NXA"), false, true));
        let long_valid = "a".repeat(255);
        let missing = dir
            .try_guard(OsStr::new(&long_valid), false, false)
            .err()
            .expect("missing long guard");
        assert_eq!(missing.kind(), io::ErrorKind::NotFound, "{missing}");
        let long_invalid = "a".repeat(256);
        assert_invalid_input(dir.try_guard(OsStr::new(&long_invalid), false, true));
        assert!(names(&path)?.is_empty());

        let nonempty = OsStr::new("nonempty.lock");
        let mut writer = dir.try_writer()?;
        writer.create_new(nonempty, b"not empty")?;
        drop(writer);
        assert_denied(dir.try_guard(nonempty, false, false));
        assert_denied(dir.try_guard(nonempty, true, false));
        assert_eq!(fs::read(path.join(nonempty))?, b"not empty");

        let linked = OsStr::new("linked.lock");
        drop(dir.try_guard(linked, false, true)?);
        fs::hard_link(path.join(linked), path.join("alias.lock"))?;
        assert_denied(dir.try_guard(linked, false, false));
        assert_denied(dir.try_guard(OsStr::new("alias.lock"), true, false));

        let broad = OsStr::new("broad.lock");
        let file = open_at_with_security(
            &dir.directory,
            &component(broad)?,
            FILE_READ_DATA | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            Some(&permissive()?),
        )?;
        drop(file);
        assert_denied(dir.try_guard(broad, false, false));
        assert_denied(dir.try_guard(broad, true, true));
        assert_eq!(fs::metadata(path.join(broad))?.len(), 0);

        let streamed = OsStr::new("streamed.lock");
        drop(dir.try_guard(streamed, false, true)?);
        let stream_security = SecurityDescriptor::current_user()?;
        let stream_component: Vec<u16> = "streamed.lock:hidden".encode_utf16().collect();
        let mut stream = open_at_with_security(
            &dir.directory,
            &stream_component,
            FILE_WRITE_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&stream_security),
        )?;
        stream.write_all(b"hidden")?;
        stream.sync_all()?;
        drop(stream);
        assert_denied(dir.try_guard(streamed, false, false));
        assert_denied(dir.try_guard(streamed, true, false));
        assert_eq!(fs::metadata(path.join(streamed))?.len(), 0);

        let directory = OsStr::new("directory.lock");
        drop(dir.open_child(directory)?);
        assert!(dir.try_guard(directory, false, false).is_err());
        assert!(dir.try_guard(directory, true, false).is_err());

        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("SystemRoot unavailable"))?;
        let outside = temp.0.join("outside-target");
        fs::create_dir(&outside)?;
        let result = Command::new(system.join(r"System32\cmd.exe"))
            .args(["/d", "/c", "mklink", "/j"])
            .arg(path.join("reparse.lock"))
            .arg(&outside)
            .output()?;
        assert!(result.status.success(), "junction fixture creation failed");
        assert!(
            dir.try_guard(OsStr::new("reparse.lock"), false, true)
                .is_err()
        );
        assert!(
            dir.try_guard(OsStr::new("reparse.lock"), true, true)
                .is_err()
        );
        fs::remove_dir(path.join("reparse.lock"))?;
        Ok(())
    }

    #[test]
    fn guard_is_released_when_the_holding_process_is_terminated() -> io::Result<()> {
        if let Some(path) = std::env::var_os(CHILD_FIXTURE) {
            let path = PathBuf::from(path);
            if path.parent() != Some(std::env::temp_dir().as_path())
                || !path
                    .file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|name| name.starts_with("nxa-private-guard-"))
            {
                return Err(io::Error::other("invalid private guard fixture path"));
            }
            let mode = std::env::var(CHILD_MODE)
                .map_err(|_| io::Error::other("missing private guard child mode"))?;
            let exclusive = match mode.as_str() {
                "shared" => false,
                "exclusive" => true,
                _ => return Err(io::Error::other("invalid private guard child mode")),
            };
            let dir = PrivateDirectory::open_existing(&path, OsStr::new("private"))?;
            let _guard = dir.try_guard(OsStr::new(GUARD), exclusive, false)?;
            println!("{CHILD_READY}");
            io::stdout().flush()?;
            // Hold the guard until termination or until the parent closes the
            // pipe on error/exit. No files or machine settings are modified here.
            let _ = io::stdin().read_exact(&mut [0]);
            return Ok(());
        }

        for mode in ["shared", "exclusive"] {
            let temp = Fixture::new()?;
            let dir = PrivateDirectory::open_or_create(&temp.0, OsStr::new("private"))?;
            let name = OsStr::new(GUARD);
            let seed = dir.try_guard(name, true, true)?;
            drop(seed);

            let mut child = GuardChild(
                Command::new(std::env::current_exe()?)
                    .args([
                        "--exact",
                        "ntfs::private::guard::tests::guard_is_released_when_the_holding_process_is_terminated",
                        "--nocapture",
                    ])
                    .env(CHILD_FIXTURE, &temp.0)
                    .env(CHILD_MODE, mode)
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
                .map_err(|_| io::Error::other(format!("private guard {mode} child never ready")))?;

            if mode == "shared" {
                let held_shared = dir.try_guard(name, false, false)?;
                assert_busy(dir.try_guard(name, true, false));
                drop(held_shared);
                assert_busy(dir.try_guard(name, true, false));
            } else {
                assert_busy(dir.try_guard(name, false, false));
                assert_busy(dir.try_guard(name, true, false));
            }
            assert!(child.0.try_wait()?.is_none(), "guard child exited early");
            eprintln!("private guard: {mode} process contention confirmed");
            child.0.kill()?;
            assert!(!child.0.wait()?.success());
            log.join().expect("guard child log thread")?;

            let reacquired = dir.try_guard(name, true, false)?;
            drop(reacquired);
            eprintln!("private guard: {mode} guard released after termination");
        }
        Ok(())
    }
}
