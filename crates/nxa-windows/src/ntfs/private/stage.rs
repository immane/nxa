//! Streaming private NTFS file staging and same-directory no-replace publication.

use std::ffi::OsStr;
use std::io::{self, Write};

use crate::ntfs::create::Stage;
use crate::ntfs::{FileIdentity, FileStamp, file_identity, file_stamp};

use super::{
    PrivateDirectory, SecurityDescriptor, data_component, not_private, verify_descriptor,
    verify_unnamed_data_stream,
};

/// A private NTFS staging file for streaming creation of one new entry.
///
/// The stage is a fresh private file in the same verified directory with an
/// exclusive data/delete handle and the explicit current-user descriptor. No
/// raw handle is exposed. Dropping an unpublished stage removes only the
/// staged entry.
///
/// [`PrivateStage::publish_new`] flushes the staged data and revalidates the
/// pinned private descriptor, identity, single-link state, unnamed-only stream
/// layout and exact streamed length before an atomic same-directory
/// `FileRenameInformation` rename with `ReplaceIfExists = FALSE`. Flushing the
/// data does not claim power-loss durability for the renamed directory entry;
/// this primitive provides no namespace-durability or store-cutover protocol.
///
/// A write or flush failure poisons the stage. Later writes and publication
/// fail without further I/O, and cleanup removes the staged entry. Failures
/// before the rename discard the stage; failures after a successful rename
/// are reported as an uncertain publication and never remove the entry.
pub struct PrivateStage<'a> {
    directory: &'a PrivateDirectory,
    directory_identity: FileIdentity,
    stage: Stage,
    identity: FileIdentity,
    written: u64,
    poisoned: bool,
    io: IoOps,
}

impl PrivateDirectory {
    /// Create a new streaming stage in this pinned private directory.
    pub fn stage_new(&self) -> io::Result<PrivateStage<'_>> {
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        let directory_identity = file_identity(&self.directory)?;
        let stage = Stage::create(&self.directory, Some(&security))?;
        let result: io::Result<FileIdentity> = (|| {
            verify_descriptor(stage.file(), &security)?;
            verify_unnamed_data_stream(stage.file())?;
            let stamp = file_stamp(stage.file())?.validate_replaceable()?;
            if stamp.size() != 0 {
                return Err(not_private());
            }
            verify_descriptor(&self.directory, &security)?;
            if file_identity(&self.directory)? != directory_identity {
                return Err(not_private());
            }
            Ok(stamp.identity())
        })();
        match result {
            Ok(identity) => Ok(PrivateStage {
                directory: self,
                directory_identity,
                stage,
                identity,
                written: 0,
                poisoned: false,
                io: IoOps::default(),
            }),
            Err(error) => Err(stage.discard(error)),
        }
    }
}

impl PrivateStage<'_> {
    /// Flush, verify and publish the staged bytes under `name`.
    ///
    /// `name` must be one valid private file component. Publication never
    /// replaces an existing entry, including a case-insensitive NTFS alias;
    /// a collision returns `AlreadyExists` and leaves the existing entry
    /// untouched. Every failure before the rename cleans up the stage. If the
    /// rename has already succeeded, a later verification failure returns an
    /// [`PublishedError`] inside the I/O error and keeps the named entry.
    /// Reopen for a fresh stamp after close before any subsequent mutation.
    pub fn publish_new(mut self, name: &OsStr) -> io::Result<FileStamp> {
        match self.finish_inner(name) {
            Ok(stamp) => Ok(stamp),
            Err(PublishFailure::BeforeRename(error)) => {
                let PrivateStage { stage, .. } = self;
                Err(stage.discard(error))
            }
            Err(PublishFailure::AfterRename(error)) => Err(error),
        }
    }

    fn finish_inner(&mut self, name: &OsStr) -> Result<FileStamp, PublishFailure> {
        if self.poisoned {
            return Err(PublishFailure::BeforeRename(poisoned()));
        }
        let leaf = data_component(name).map_err(PublishFailure::BeforeRename)?;
        let security = SecurityDescriptor::current_user().map_err(PublishFailure::BeforeRename)?;
        self.verify_directory(&security)
            .map_err(PublishFailure::BeforeRename)?;
        if let Err(error) = self.io.flush(&self.stage) {
            self.poisoned = true;
            return Err(PublishFailure::BeforeRename(error));
        }
        self.verify_staged(&security)
            .map_err(PublishFailure::BeforeRename)?;
        if let Err(error) = self.io.rename(&mut self.stage, &leaf) {
            return Err(PublishFailure::BeforeRename(error));
        }
        // The rename is the publication point. Never clean up from here on.
        if let Err(error) = self.io.after_rename() {
            return Err(PublishFailure::AfterRename(published(error)));
        }
        self.verify_staged(&security)
            .map_err(|error| PublishFailure::AfterRename(published(error)))
    }

    fn verify_directory(&self, security: &SecurityDescriptor) -> io::Result<()> {
        verify_descriptor(&self.directory.directory, security)?;
        if file_identity(&self.directory.directory)? != self.directory_identity {
            return Err(not_private());
        }
        Ok(())
    }

    fn verify_staged(&self, security: &SecurityDescriptor) -> io::Result<FileStamp> {
        self.verify_directory(security)?;
        verify_descriptor(self.stage.file(), security)?;
        verify_unnamed_data_stream(self.stage.file())?;
        let stamp = file_stamp(self.stage.file())?.validate_replaceable()?;
        if stamp.identity() != self.identity || stamp.size() != self.written {
            return Err(not_private());
        }
        verify_descriptor(self.stage.file(), security)?;
        verify_descriptor(&self.directory.directory, security)?;
        if file_stamp(self.stage.file())? != stamp {
            return Err(not_private());
        }
        Ok(stamp)
    }
}

impl Write for PrivateStage<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.poisoned {
            return Err(poisoned());
        }
        if bytes.is_empty() {
            return Ok(0);
        }
        if bytes.len() as u64 > i64::MAX as u64 - self.written {
            self.poisoned = true;
            return Err(invalid_length());
        }
        let count = match self.io.write(&mut self.stage, bytes) {
            Ok(count) => count,
            Err(error) => {
                self.poisoned = true;
                return Err(error);
            }
        };
        if count == 0 {
            self.poisoned = true;
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "private NTFS stage write made no progress",
            ));
        }
        if count > bytes.len() {
            self.poisoned = true;
            return Err(io::Error::other(
                "private NTFS stage write exceeded its buffer",
            ));
        }
        self.written += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.poisoned {
            return Err(poisoned());
        }
        if let Err(error) = self.io.flush(&self.stage) {
            self.poisoned = true;
            return Err(error);
        }
        Ok(())
    }
}

enum PublishFailure {
    BeforeRename(io::Error),
    AfterRename(io::Error),
}

/// A no-replace rename succeeded but the post-publication check failed.
/// Reconcile the named object before attempting any further publication.
#[derive(Debug)]
pub struct PublishedError(io::Error);

impl std::fmt::Display for PublishedError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            output,
            "private NTFS stage was published but final verification failed; the named entry was retained: {}",
            self.0
        )
    }
}

impl std::error::Error for PublishedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

fn published(error: io::Error) -> io::Error {
    io::Error::other(PublishedError(error))
}

fn poisoned() -> io::Error {
    io::Error::other("private NTFS stage is poisoned; abandon and restage")
}

fn invalid_length() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "private NTFS stage length overflow",
    )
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
    rename_error: bool,
    after_rename_error: bool,
}

impl IoOps {
    #[cfg(test)]
    fn write(&mut self, stage: &mut Stage, bytes: &[u8]) -> io::Result<usize> {
        let mut length = bytes.len();
        if let Some(cap) = self.faults.short_write {
            length = length.min(cap);
        }
        if let Some(remaining) = self.faults.write_error_after.as_mut() {
            if *remaining == 0 {
                return Err(io::Error::other(
                    "injected private NTFS stage write failure",
                ));
            }
            length = length.min(*remaining);
        }
        let result = {
            let mut file = stage.file();
            file.write(&bytes[..length])
        };
        if let (Some(remaining), Ok(count)) = (self.faults.write_error_after.as_mut(), &result) {
            *remaining -= *count;
        }
        result
    }

    #[cfg(not(test))]
    fn write(&mut self, stage: &mut Stage, bytes: &[u8]) -> io::Result<usize> {
        let mut file = stage.file();
        file.write(bytes)
    }

    #[cfg(test)]
    fn flush(&mut self, stage: &Stage) -> io::Result<()> {
        if self.faults.flush_error {
            return Err(io::Error::other(
                "injected private NTFS stage flush failure",
            ));
        }
        stage.file().sync_all()
    }

    #[cfg(not(test))]
    fn flush(&mut self, stage: &Stage) -> io::Result<()> {
        stage.file().sync_all()
    }

    #[cfg(test)]
    fn rename(&mut self, stage: &mut Stage, name: &[u16]) -> io::Result<()> {
        if self.faults.rename_error {
            return Err(io::Error::other(
                "injected private NTFS stage rename failure",
            ));
        }
        stage.publish_no_replace(name)
    }

    #[cfg(not(test))]
    fn rename(&mut self, stage: &mut Stage, name: &[u16]) -> io::Result<()> {
        stage.publish_no_replace(name)
    }

    #[cfg(test)]
    fn after_rename(&mut self) -> io::Result<()> {
        if self.faults.after_rename_error {
            return Err(io::Error::other(
                "injected private NTFS post-rename failure",
            ));
        }
        Ok(())
    }

    #[cfg(not(test))]
    fn after_rename(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN_IF};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW};
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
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
                    "nxa-private-stage-{}-{}",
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
                eprintln!("private stage fixture cleanup failed: {error}");
            }
        }
    }

    fn entries(path: &Path) -> io::Result<Vec<OsString>> {
        let mut names = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort_unstable();
        Ok(names)
    }

    fn one_staged_entry(path: &Path) -> io::Result<OsString> {
        let names = entries(path)?;
        assert_eq!(names.len(), 1, "{names:?}");
        let name = names.into_iter().next().expect("one staged entry");
        let wide: Vec<u16> = name.encode_wide().collect();
        assert!(crate::path::is_staging_name(&wide), "{name:?}");
        Ok(name)
    }

    fn assert_denied<T>(result: io::Result<T>) {
        let error = result.err().expect("expected private stage refusal");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    }

    fn set_broad_dacl(path: &Path) -> io::Result<()> {
        let sid = current_user_sid_text()?;
        let descriptor = SecurityDescriptor::from_sddl(&format!(
            "O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FR;;;WD)"
        ))?;
        let mut present = 0;
        let mut dacl = null_mut();
        let mut defaulted = 0;
        // SAFETY: the descriptor and output slots are live for the call.
        if unsafe {
            GetSecurityDescriptorDacl(
                descriptor.as_ptr().cast_mut().cast(),
                &mut present,
                &mut dacl,
                &mut defaulted,
            )
        } == 0
            || present == 0
            || dacl.is_null()
        {
            return Err(io::Error::last_os_error());
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path is terminated and the DACL stays live for the call.
        let result = unsafe {
            SetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                dacl,
                null_mut(),
            )
        };
        if result != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        Ok(())
    }

    #[test]
    fn streams_and_publishes_a_new_private_entry() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let security = SecurityDescriptor::current_user()?;

        let mut stage = dir.stage_new()?;
        verify_descriptor(stage.stage.file(), &security)?;
        verify_unnamed_data_stream(stage.stage.file())?;
        stage.write_all(b"head-")?;
        stage.flush()?;
        stage.write_all(b"body")?;
        let name = OsStr::new("payload.bin");
        let stamp = stage.publish_new(name)?;
        assert_eq!(stamp.size(), 9);
        assert!(stamp.has_single_link());
        assert_eq!(fs::read(path.join(name))?, b"head-body");
        assert_eq!(entries(&path)?, [name.to_os_string()]);

        let reopened = dir.open_stream(name)?;
        assert_eq!(reopened.stamp()?.identity(), stamp.identity());
        assert_eq!(reopened.stamp()?.size(), 9);

        let empty = dir.stage_new()?.publish_new(OsStr::new("empty.bin"))?;
        assert_eq!(empty.size(), 0);
        assert_eq!(fs::read(path.join("empty.bin"))?, b"");
        Ok(())
    }

    #[test]
    fn collision_preserves_original_and_cleans_the_stage() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let name = OsStr::new("session.json");

        let mut pending = dir.stage_new()?;
        pending.write_all(b"new bytes")?;
        let mut first = dir.stage_new()?;
        first.write_all(b"original bytes")?;
        let stamp = first.publish_new(name)?;
        assert_eq!(stamp.size(), 14);

        let error = pending.publish_new(name).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(path.join(name))?, b"original bytes");
        assert_eq!(entries(&path)?, [name.to_os_string()]);

        let alias = PrivateDirectory::open_existing(&fixture.0, OsStr::new("PRIVATE"))?;
        let mut second = alias.stage_new()?;
        second.write_all(b"other bytes")?;
        let error = second.publish_new(OsStr::new("SESSION.JSON")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(path.join(name))?, b"original bytes");
        assert_eq!(entries(&path)?, [name.to_os_string()]);
        Ok(())
    }

    #[test]
    fn invalid_destination_names_clean_up_the_stage() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        for name in [
            "",
            ".",
            "..",
            r"nested\file.bin",
            "nested/file.bin",
            "file:stream",
            "NXA.LCK",
            "owner",
            "trailing.",
            "CON",
        ] {
            let mut stage = dir.stage_new()?;
            stage.write_all(b"refused")?;
            let error = stage.publish_new(OsStr::new(name)).unwrap_err();
            assert_eq!(
                error.kind(),
                io::ErrorKind::InvalidInput,
                "{name:?}: {error}"
            );
            assert!(entries(&path)?.is_empty());
        }
        let mut staging = dir.stage_new()?;
        staging.write_all(b"reserved")?;
        let error = staging.publish_new(OsStr::new("N0000001.NXA")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(entries(&path)?.is_empty());
        Ok(())
    }

    #[test]
    fn broad_directory_acl_is_refused_before_and_during_staging() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        set_broad_dacl(&path)?;
        assert_denied(dir.stage_new());
        assert!(entries(&path)?.is_empty());

        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        stage.write_all(b"payload")?;
        set_broad_dacl(&path)?;
        assert_denied(stage.publish_new(OsStr::new("target.bin")));
        assert!(!path.join("target.bin").try_exists()?);
        assert!(entries(&path)?.is_empty());
        Ok(())
    }

    #[test]
    fn staged_file_acl_and_alternate_stream_tampering_are_refused() -> io::Result<()> {
        #[cfg(test)]
        fn sharing_violation(error: io::Error) {
            assert_eq!(
                error.raw_os_error(),
                Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32),
                "{error}"
            );
        }

        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        stage.write_all(b"payload")?;
        let staged = one_staged_entry(&path)?;
        set_broad_dacl(&path.join(&staged))?;
        let error = stage.publish_new(OsStr::new("target.bin")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(!path.join("target.bin").try_exists()?);
        assert!(entries(&path)?.is_empty());

        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        stage.write_all(b"payload")?;
        let staged = one_staged_entry(&path)?;
        let security = SecurityDescriptor::current_user()?;
        let mut stream_name: Vec<u16> = staged.encode_wide().collect();
        stream_name.extend(":hidden".encode_utf16());
        let hidden = open_at_with_security(
            &dir.directory,
            &stream_name,
            FILE_WRITE_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&security),
        )
        .unwrap_err();
        sharing_violation(hidden);
        let stamp = stage.publish_new(OsStr::new("target.bin"))?;
        assert_eq!(stamp.size(), 7);
        assert_eq!(fs::read(path.join("target.bin"))?, b"payload");
        assert_eq!(entries(&path)?, [OsString::from("target.bin")]);
        let reopened = dir.open_stream(OsStr::new("target.bin"))?;
        assert_eq!(reopened.stamp()?.size(), 7);
        Ok(())
    }

    #[test]
    fn exact_staged_size_is_verified_before_publication() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        stage.write_all(b"abc")?;
        {
            let mut file = stage.stage.file();
            file.write_all(b"extra")?;
            file.sync_all()?;
        }
        let error = stage.publish_new(OsStr::new("target.bin")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(!path.join("target.bin").try_exists()?);
        assert!(entries(&path)?.is_empty());
        Ok(())
    }

    #[test]
    fn write_failure_poisons_the_stage_and_cleans_up() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        stage.io.faults.short_write = Some(2);
        stage.write_all(b"short-write-data")?;
        assert_eq!(stage.written, 16);
        stage.io.faults.short_write = None;
        stage.io.faults.write_error_after = Some(3);
        let error = stage.write_all(b"0123456789").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
        assert!(stage.poisoned);
        assert_eq!(stage.written, 19);
        let refused = stage.write(b"more").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::Other, "{refused}");
        let refused = stage.flush().unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::Other, "{refused}");
        let error = stage.publish_new(OsStr::new("target.bin")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
        assert!(!path.join("target.bin").try_exists()?);
        assert!(entries(&path)?.is_empty());
        Ok(())
    }

    #[test]
    fn flush_failure_poisons_or_cleans_up_before_publication() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        stage.write_all(b"payload")?;
        stage.io.faults.flush_error = true;
        let error = stage.publish_new(OsStr::new("target.bin")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
        assert!(error.to_string().contains("flush"), "{error}");
        assert!(!path.join("target.bin").try_exists()?);
        assert!(entries(&path)?.is_empty());

        let mut explicit = dir.stage_new()?;
        explicit.write_all(b"more")?;
        explicit.io.faults.flush_error = true;
        let error = explicit.flush().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
        assert!(explicit.poisoned);
        let refused = explicit.write(b"data").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::Other, "{refused}");
        drop(explicit);
        assert!(entries(&path)?.is_empty());
        Ok(())
    }

    #[test]
    fn rename_failure_cleans_up_and_post_rename_failure_retains_entry() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");

        let mut failed = dir.stage_new()?;
        failed.write_all(b"payload")?;
        failed.io.faults.rename_error = true;
        let error = failed.publish_new(OsStr::new("target.bin")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
        assert!(!path.join("target.bin").try_exists()?);
        assert!(entries(&path)?.is_empty());

        let mut published = dir.stage_new()?;
        published.write_all(b"published")?;
        published.io.faults.after_rename_error = true;
        let error = published.publish_new(OsStr::new("target.bin")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
        assert!(
            error
                .get_ref()
                .is_some_and(|cause| cause.is::<PublishedError>())
        );
        assert_eq!(fs::read(path.join("target.bin"))?, b"published");
        assert_eq!(entries(&path)?, [OsString::from("target.bin")]);
        Ok(())
    }

    #[test]
    fn abandoned_or_dropped_poisoned_stage_is_removed() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        stage.write_all(b"abandoned")?;
        one_staged_entry(&path)?;
        drop(stage);
        assert!(entries(&path)?.is_empty());
        assert!(!path.join("target.bin").try_exists()?);

        let mut poisoned = dir.stage_new()?;
        poisoned.write_all(b"data")?;
        poisoned.io.faults.write_error_after = Some(0);
        assert!(poisoned.write(b"more").is_err());
        assert!(poisoned.poisoned);
        drop(poisoned);
        assert!(entries(&path)?.is_empty());
        Ok(())
    }

    #[test]
    fn streams_a_large_file_after_the_old_sixteen_mib_limit() -> io::Result<()> {
        const CHUNK: usize = 64 * 1024;
        const CHUNKS: usize = 257;
        let fixture = Fixture::new()?;
        let dir = fixture.private()?;
        let path = fixture.0.join("private");
        let mut stage = dir.stage_new()?;
        let chunk: Vec<u8> = (0..CHUNK).map(|index| (index % 251) as u8).collect();
        for _ in 0..CHUNKS {
            stage.write_all(&chunk)?;
        }
        let expected_length = (CHUNK * CHUNKS) as u64;
        assert_eq!(stage.written, expected_length);
        let stamp = stage.publish_new(OsStr::new("large.bin"))?;
        assert_eq!(stamp.size(), expected_length);
        assert!(stamp.has_single_link());
        assert_eq!(entries(&path)?, [OsString::from("large.bin")]);

        let stream = dir.open_stream(OsStr::new("large.bin"))?;
        assert_eq!(stream.stamp()?.size(), expected_length);
        let mut head = [0u8; 8];
        assert_eq!(stream.read_at(&mut head, 0)?, 8);
        assert_eq!(&head, &chunk[..8]);
        let offset = expected_length - 8;
        let mut tail = [0u8; 8];
        assert_eq!(stream.read_at(&mut tail, offset)?, 8);
        assert_eq!(&tail, &chunk[CHUNK - 8..]);
        Ok(())
    }
}
