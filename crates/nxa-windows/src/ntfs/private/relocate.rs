//! No-clobber same-parent moves for verified private NTFS files.

use std::ffi::OsStr;
use std::fs::File;
use std::io;

use windows_sys::Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_READONLY, FILE_READ_DATA, READ_CONTROL,
};

use super::super::create::rename_new;
use super::super::{FileStamp, file_stamp, open_at};
use super::{
    PrivateDirectory, SecurityDescriptor, data_component, not_private, sharing_violation,
    verify_descriptor, verify_unnamed_data_stream,
};

impl PrivateDirectory {
    /// Move an already validated private file to an unoccupied sibling name.
    ///
    /// The source is opened with `DELETE` access and no sharing, so an open
    /// reader, writer or delete handle reports `WouldBlock` without changing
    /// anything. Its exact `expected` stamp, current-user owner/DACL, single
    /// link, read-only attribute, unnamed-only data stream and reparse type are
    /// checked both after opening and immediately before the move. Both names
    /// must be valid, non-reserved single private components.
    ///
    /// The move is a same-parent, handle-relative, no-replace rename. The
    /// destination is never looked up or replaced: a collision fails with
    /// `AlreadyExists`, and the kernel performs the last existence check. This
    /// performs no fallible work after the rename and provides no durability,
    /// cleanup authority or transaction recovery. The caller owns the pending
    /// transaction and must reopen and validate its fresh stamp separately.
    pub fn move_existing_new(
        &self,
        source: &OsStr,
        expected: FileStamp,
        destination: &OsStr,
    ) -> io::Result<()> {
        if source.eq_ignore_ascii_case(destination) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let destination = data_component(destination)?;
        let file = self.open_for_disposition(source, expected)?;
        // No fallible work may follow this rename.
        rename_new(&file, &destination)
            .map_err(|error| sharing_violation(error, "private NTFS move is busy"))
    }

    pub(super) fn open_for_disposition(
        &self,
        name: &OsStr,
        expected: FileStamp,
    ) -> io::Result<File> {
        let source = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        let file = open_at(
            &self.directory,
            &source,
            FILE_READ_DATA | READ_CONTROL | DELETE,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )
        .map_err(|error| sharing_violation(error, "private NTFS entry is busy"))?;
        validate_source(&file, &security, expected)?;
        verify_descriptor(&self.directory, &security)?;
        validate_source(&file, &security, expected)?;

        Ok(file)
    }
}

fn validate_source(
    file: &File,
    security: &SecurityDescriptor,
    expected: FileStamp,
) -> io::Result<()> {
    verify_descriptor(file, security)?;
    verify_unnamed_data_stream(file)?;
    let stamp = file_stamp(file)?;
    if !stamp.has_single_link() || stamp.attributes & FILE_ATTRIBUTE_READONLY != 0 {
        return Err(not_private());
    }
    if stamp != expected {
        return Err(changed_source());
    }
    Ok(())
}

fn changed_source() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "private NTFS entry changed")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN_IF;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
    };

    use super::*;
    use crate::ntfs::open_at_with_security;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> io::Result<Self> {
            for _ in 0..32 {
                let path = std::env::temp_dir().join(format!(
                    "nxa-private-relocate-{}-{}",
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

        fn private(&self) -> io::Result<(PrivateDirectory, PathBuf)> {
            let directory = PrivateDirectory::open_or_create(&self.0, OsStr::new("private"))?;
            Ok((directory, self.0.join("private")))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("private relocate fixture cleanup failed: {error}");
            }
        }
    }

    fn observed_stamp(dir: &PrivateDirectory, name: &OsStr) -> io::Result<FileStamp> {
        let file = open_at(
            &dir.directory,
            &data_component(name)?,
            FILE_READ_DATA | READ_CONTROL,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        file_stamp(&file)
    }

    fn make_file(
        dir: &PrivateDirectory,
        path: &Path,
        name: &str,
        bytes: &[u8],
    ) -> io::Result<FileStamp> {
        dir.try_writer()?.create_new(OsStr::new(name), bytes)?;
        assert_eq!(fs::read(path.join(name))?, bytes);
        observed_stamp(dir, OsStr::new(name))
    }

    #[test]
    fn move_refuses_stale_source_snapshot() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let (dir, path) = fixture.private()?;
        let source = "source.bin";
        let destination = "destination.bin";
        let expected = make_file(&dir, &path, source, b"original")?;

        fs::rename(path.join(source), path.join("old.bin"))?;
        let replacement = make_file(&dir, &path, source, b"original")?;
        assert_ne!(expected.identity(), replacement.identity());

        let error = dir
            .move_existing_new(OsStr::new(source), expected, OsStr::new(destination))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
        assert_eq!(
            observed_stamp(&dir, OsStr::new(source))?.identity(),
            replacement.identity()
        );
        assert_eq!(fs::read(path.join(source))?, b"original");
        assert_eq!(
            observed_stamp(&dir, OsStr::new("old.bin"))?.identity(),
            expected.identity()
        );
        assert_eq!(fs::read(path.join("old.bin"))?, b"original");
        assert!(!path.join(destination).try_exists()?);
        Ok(())
    }

    #[test]
    fn move_refuses_occupied_destination() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let (dir, path) = fixture.private()?;
        let source = make_file(&dir, &path, "source.bin", b"source")?;
        let destination = make_file(&dir, &path, "destination.bin", b"destination")?;

        let error = dir
            .move_existing_new(
                OsStr::new("source.bin"),
                source,
                OsStr::new("destination.bin"),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(
            observed_stamp(&dir, OsStr::new("source.bin"))?.identity(),
            source.identity()
        );
        assert_eq!(fs::read(path.join("source.bin"))?, b"source");
        assert_eq!(
            observed_stamp(&dir, OsStr::new("destination.bin"))?.identity(),
            destination.identity()
        );
        assert_eq!(fs::read(path.join("destination.bin"))?, b"destination");
        Ok(())
    }

    #[test]
    fn publication_gap_intruder_is_not_replaced() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let (dir, path) = fixture.private()?;
        let old = make_file(&dir, &path, "state.json", b"old")?;

        dir.move_existing_new(OsStr::new("state.json"), old, OsStr::new("state.old"))?;
        assert!(!path.join("state.json").try_exists()?);
        assert_eq!(
            observed_stamp(&dir, OsStr::new("state.old"))?.identity(),
            old.identity()
        );

        let intruder = make_file(&dir, &path, "state.json", b"intruder")?;
        let staged = make_file(&dir, &path, "state.new", b"new")?;
        let error = dir
            .move_existing_new(OsStr::new("state.new"), staged, OsStr::new("state.json"))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(
            observed_stamp(&dir, OsStr::new("state.json"))?.identity(),
            intruder.identity()
        );
        assert_eq!(fs::read(path.join("state.json"))?, b"intruder");
        assert_eq!(
            observed_stamp(&dir, OsStr::new("state.new"))?.identity(),
            staged.identity()
        );
        assert_eq!(fs::read(path.join("state.new"))?, b"new");
        Ok(())
    }

    #[test]
    fn held_reader_is_busy_until_closed() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let (dir, path) = fixture.private()?;
        let source = "source.json";
        let destination = "moved.json";
        let expected = make_file(&dir, &path, source, b"payload")?;
        let reader = dir.open_stream(OsStr::new(source))?;

        let error = dir
            .move_existing_new(OsStr::new(source), expected, OsStr::new(destination))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
        let mut observed = [0u8; 7];
        assert_eq!(reader.read_at(&mut observed, 0)?, 7);
        assert_eq!(&observed, b"payload");
        assert!(!path.join(destination).try_exists()?);

        drop(reader);
        dir.move_existing_new(OsStr::new(source), expected, OsStr::new(destination))?;
        assert!(!path.join(source).try_exists()?);
        assert_eq!(
            observed_stamp(&dir, OsStr::new(destination))?.identity(),
            expected.identity()
        );
        assert_eq!(fs::read(path.join(destination))?, b"payload");
        Ok(())
    }

    #[test]
    fn move_aside_promote_new_and_reopen_identity() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let (dir, path) = fixture.private()?;
        let old = make_file(&dir, &path, "current.json", b"old")?;
        let new = make_file(&dir, &path, "replacement.json", b"new")?;
        assert_ne!(old.identity(), new.identity());

        dir.move_existing_new(OsStr::new("current.json"), old, OsStr::new("current.old"))?;
        assert!(!path.join("current.json").try_exists()?);
        assert_eq!(
            observed_stamp(&dir, OsStr::new("current.old"))?.identity(),
            old.identity()
        );

        dir.move_existing_new(
            OsStr::new("replacement.json"),
            new,
            OsStr::new("current.json"),
        )?;
        assert!(!path.join("replacement.json").try_exists()?);
        let reopened = dir.open_stream(OsStr::new("current.json"))?;
        let fresh = reopened.stamp()?;
        assert_eq!(fresh.identity(), new.identity());
        assert!(fresh.has_single_link());
        assert_eq!(fresh.size(), 3);
        assert_eq!(fs::read(path.join("current.json"))?, b"new");
        assert_eq!(
            observed_stamp(&dir, OsStr::new("current.old"))?.identity(),
            old.identity()
        );
        Ok(())
    }

    #[test]
    fn refuses_reserved_names_and_unsafe_sources() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let (dir, path) = fixture.private()?;
        let valid = make_file(&dir, &path, "valid.bin", b"valid")?;

        for reserved in ["owner", "OWNER", "NXA.LCK", "nxa.lck"] {
            for (source, destination) in [(reserved, "destination.bin"), ("valid.bin", reserved)] {
                let error = dir
                    .move_existing_new(OsStr::new(source), valid, OsStr::new(destination))
                    .unwrap_err();
                assert_eq!(
                    error.kind(),
                    io::ErrorKind::InvalidInput,
                    "{source} -> {destination}: {error}"
                );
            }
        }
        let staging = dir
            .move_existing_new(OsStr::new("valid.bin"), valid, OsStr::new("N0000001.NXA"))
            .unwrap_err();
        assert_eq!(staging.kind(), io::ErrorKind::PermissionDenied);
        for name in [
            "",
            ".",
            "..",
            r"folder\file",
            "file:stream",
            "trailing.",
            "aux.txt",
        ] {
            let source_error = dir
                .move_existing_new(OsStr::new(name), valid, OsStr::new("destination.bin"))
                .unwrap_err();
            assert_eq!(
                source_error.kind(),
                io::ErrorKind::InvalidInput,
                "{name}: {source_error}"
            );
            let destination_error = dir
                .move_existing_new(OsStr::new("valid.bin"), valid, OsStr::new(name))
                .unwrap_err();
            assert_eq!(
                destination_error.kind(),
                io::ErrorKind::InvalidInput,
                "{name}: {destination_error}"
            );
        }

        let readonly_path = path.join("readonly.bin");
        make_file(&dir, &path, "readonly.bin", b"readonly")?;
        let original = fs::metadata(&readonly_path)?.permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&readonly_path, readonly)?;
        let readonly_stamp = observed_stamp(&dir, OsStr::new("readonly.bin"))?;
        let error = dir
            .move_existing_new(
                OsStr::new("readonly.bin"),
                readonly_stamp,
                OsStr::new("readonly.moved"),
            )
            .unwrap_err();
        fs::set_permissions(&readonly_path, original)?;
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(readonly_path.try_exists()?);

        make_file(&dir, &path, "linked.bin", b"linked")?;
        fs::hard_link(path.join("linked.bin"), path.join("alias.bin"))?;
        let linked_stamp = observed_stamp(&dir, OsStr::new("linked.bin"))?;
        let error = dir
            .move_existing_new(
                OsStr::new("linked.bin"),
                linked_stamp,
                OsStr::new("linked.moved"),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        fs::remove_file(path.join("alias.bin"))?;
        assert!(path.join("linked.bin").try_exists()?);

        make_file(&dir, &path, "streamed.bin", b"body")?;
        let security = SecurityDescriptor::current_user()?;
        let stream_name: Vec<u16> = "streamed.bin:hidden".encode_utf16().collect();
        let mut stream = open_at_with_security(
            &dir.directory,
            &stream_name,
            FILE_WRITE_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&security),
        )?;
        stream.write_all(b"hidden")?;
        drop(stream);
        let streamed_stamp = observed_stamp(&dir, OsStr::new("streamed.bin"))?;
        let error = dir
            .move_existing_new(
                OsStr::new("streamed.bin"),
                streamed_stamp,
                OsStr::new("streamed.moved"),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(path.join("streamed.bin").try_exists()?);
        Ok(())
    }
}
