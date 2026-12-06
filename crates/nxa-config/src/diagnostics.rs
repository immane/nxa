//! Private, bounded metadata logs; never a transcript or provider wire log.
//!
//! The log is a local presentation sink: the in-process TUI and the stdio
//! child both attach the same implementation to their runtimes, so retention,
//! permissions and write-failure reporting stay identical across backends.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MAX_FILE_BYTES: u64 = 1_048_576;
const MAX_RECORD_BYTES: usize = 4096;

/// Returns the user-local application data directory for automatic session
/// storage and its adjacent diagnostics log, when a supported Unix home/state
/// location is available.
#[must_use]
pub fn default_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| home.join("Library/Application Support/nxa/sessions"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".local/state"))
            })?;
        base.is_absolute().then(|| base.join("nxa/sessions"))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// One private, rotating runtime-metadata log.
#[derive(Clone, Debug)]
pub struct DiagnosticLog {
    files: Option<Arc<Mutex<LogFiles>>>,
    failed: Arc<AtomicBool>,
}

#[derive(Debug)]
struct LogFiles {
    current: PathBuf,
    previous: PathBuf,
    lock: File,
    max_bytes: u64,
}

impl DiagnosticLog {
    /// Opens the process-local default log under the application data
    /// directory.
    pub fn open_default() -> io::Result<Self> {
        let sessions = default_data_dir()
            .ok_or_else(|| io::Error::other("local diagnostics directory is unavailable"))?;
        Self::open(&sessions.with_file_name("logs"), MAX_FILE_BYTES)
    }

    /// Returns the file path [`Self::open_default`] writes to, when the
    /// platform has a local application data directory.
    #[must_use]
    pub fn default_file_path() -> Option<PathBuf> {
        default_data_dir().map(|sessions| sessions.with_file_name("logs").join("tui-runtime.log"))
    }

    /// Opens an explicitly named log file. The parent directory must already
    /// be private (or is created private); rotation uses `<file>.1` and the
    /// cross-process lock uses `<file>` with a `lock` extension.
    pub fn open_file(path: &Path) -> io::Result<Self> {
        let file_name = path
            .file_name()
            .ok_or_else(|| io::Error::other("diagnostic log path has no file name"))?;
        let directory = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let mut previous = file_name.to_os_string();
        previous.push(".1");
        let lock = Path::new(file_name).with_extension("lock");
        Self::open_named(
            directory,
            Path::new(file_name),
            Path::new(&previous),
            &lock,
            MAX_FILE_BYTES,
        )
    }

    fn open(directory: &Path, max_bytes: u64) -> io::Result<Self> {
        Self::open_named(
            directory,
            Path::new("tui-runtime.log"),
            Path::new("tui-runtime.log.1"),
            Path::new("tui-runtime.lock"),
            max_bytes,
        )
    }

    fn open_named(
        directory: &Path,
        current_name: &Path,
        previous_name: &Path,
        lock_name: &Path,
        max_bytes: u64,
    ) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
            let metadata = fs::symlink_metadata(directory)?;
            if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other(
                    "local diagnostics directory must be private",
                ));
            }
            let current = directory.join(current_name);
            let previous = directory.join(previous_name);
            let lock = private_file(&directory.join(lock_name))?;
            check_file(&previous)?;
            private_file(&current)?;
            Ok(Self {
                files: Some(Arc::new(Mutex::new(LogFiles {
                    current,
                    previous,
                    lock,
                    max_bytes,
                }))),
                failed: Arc::new(AtomicBool::new(false)),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (directory, current_name, previous_name, lock_name, max_bytes);
            Err(io::Error::other(
                "private local diagnostics are unsupported",
            ))
        }
    }

    /// Consumes the pending write-failure flag, if any.
    pub fn take_failure(&self) -> bool {
        self.failed.swap(false, Ordering::Relaxed)
    }

    /// Reports whether a write has failed since the log was opened.
    #[must_use]
    pub fn write_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

fn check_file(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                if !metadata.is_file()
                    || metadata.permissions().mode() & 0o077 != 0
                    || metadata.nlink() != 1
                {
                    return Err(io::Error::other(
                        "local diagnostic file must be private and regular",
                    ));
                }
            }
            #[cfg(not(unix))]
            let _ = metadata;
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn private_file(path: &Path) -> io::Result<File> {
    check_file(path)?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    check_file(path)?;
    Ok(file)
}

impl DiagnosticLog {
    fn write_record(&self, bytes: &[u8]) -> io::Result<usize> {
        let Some(files) = self.files.as_ref() else {
            return Err(io::Error::other("diagnostic log is unavailable"));
        };
        let files = files
            .lock()
            .map_err(|_| io::Error::other("diagnostic log lock poisoned"))?;
        // Reject, rather than truncate, an unexpectedly large record.
        if bytes.len() > MAX_RECORD_BYTES || bytes.len() as u64 > files.max_bytes {
            return Err(io::Error::other("diagnostic record exceeds its bound"));
        }
        // The stable lock file serializes rotation across TUI processes too.
        files.lock.lock()?;
        let result = (|| {
            let current = &files.current;
            let previous = &files.previous;
            check_file(previous)?;
            let mut file = private_file(current)?;
            if file.metadata()?.len().saturating_add(bytes.len() as u64) > files.max_bytes {
                drop(file);
                fs::rename(current, previous)?;
                file = private_file(current)?;
            }
            file.write_all(bytes)?;
            file.flush()?;
            Ok(bytes.len())
        })();
        let unlock = files.lock.unlock();
        result.and_then(|written| unlock.map(|()| written))
    }
}

impl Write for DiagnosticLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = self.write_record(bytes);
        if result.is_err() {
            self.failed.store(true, Ordering::Relaxed);
        }
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

    fn directory() -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "nxa-diagnostics-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    #[test]
    fn runtime_metadata_is_persisted_and_survives_reopening() {
        let directory = directory();
        let mut log = DiagnosticLog::open(&directory, MAX_FILE_BYTES).unwrap();
        log.write_all(
            b"timestamp_unix_s=1 nxa-runtime: context budget configured_items=8192 effective_items=8192 max_bytes=8192\n",
        )
        .unwrap();
        let text = fs::read_to_string(directory.join("tui-runtime.log")).unwrap();
        assert!(text.contains("timestamp_unix_s="));
        assert!(text.contains("nxa-runtime: context budget configured_items="));
        drop(log);
        let reopened = DiagnosticLog::open(&directory, MAX_FILE_BYTES).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join("tui-runtime.log")).unwrap(),
            text
        );
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn log_rotates_with_bounded_retention_and_private_permissions() {
        let directory = directory();
        let mut log = DiagnosticLog::open(&directory, 16).unwrap();
        let observer = log.clone();
        let mut other = DiagnosticLog::open(&directory, 16).unwrap();
        log.write_all(b"first record\n").unwrap();
        other.write_all(b"second record\n").unwrap();
        log.write_all(b"third record\n").unwrap();
        assert_eq!(
            fs::read(directory.join("tui-runtime.log")).unwrap(),
            b"third record\n"
        );
        assert_eq!(
            fs::read(directory.join("tui-runtime.log.1")).unwrap(),
            b"second record\n"
        );
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 3);
        for name in ["tui-runtime.log", "tui-runtime.log.1", "tui-runtime.lock"] {
            let metadata = fs::metadata(directory.join(name)).unwrap();
            assert_eq!(metadata.permissions().mode() & 0o077, 0);
            assert!(metadata.len() <= 16);
        }
        assert!(log.write_all(&[b'x'; MAX_RECORD_BYTES + 1]).is_err());
        assert!(observer.write_failed());
        assert!(observer.take_failure());
        assert!(!log.take_failure());
        drop((log, other, observer));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn log_refuses_symlinks_and_public_directories() {
        let directory = directory();
        let target = directory.join("target");
        fs::write(&target, b"untouched").unwrap();
        symlink(&target, directory.join("tui-runtime.log")).unwrap();
        assert!(DiagnosticLog::open(&directory, 16).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(DiagnosticLog::open(&directory, 16).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn open_file_uses_the_named_file_and_private_permissions() {
        let directory = directory();
        let path = directory.join("runtime.log");
        let mut log = DiagnosticLog::open_file(&path).unwrap();
        log.write_all(b"record\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"record\n");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        assert!(directory.join("runtime.lock").is_file());
        drop(log);
        fs::remove_dir_all(directory).unwrap();
    }
}
