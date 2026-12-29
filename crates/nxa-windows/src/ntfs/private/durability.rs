//! Opt-in native namespace-flush probe for private NTFS directories.
//!
//! This test is deliberately ignored. It is intended only for explicit
//! execution by a non-elevated standard user on native Windows 11 x64 with
//! synthetic data under a fixed local NTFS volume. It never auto-skips: a
//! non-NTFS/non-local volume, denied access, unsupported directory flush, or
//! any other OS failure returns the original `io::Error` and fails the test.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::super::FileStamp;
use super::PrivateDirectory;

static NEXT: AtomicU64 = AtomicU64::new(0);
const PRIVATE_NAME: &str = "private";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> io::Result<Self> {
        for _ in 0..32 {
            let path = std::env::temp_dir().join(format!(
                "nxa-private-durability-{}-{}",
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
            eprintln!("private durability fixture cleanup failed: {error}");
        }
    }
}

fn sync_directory(directory: &PrivateDirectory) -> io::Result<()> {
    if let Err(error) = directory.sync_namespace() {
        eprintln!(
            "private NTFS directory sync_all failed: {error} (raw OS error {:?})",
            error.raw_os_error()
        );
        return Err(error);
    }
    Ok(())
}

fn fresh_stamp(directory: &PrivateDirectory, name: &OsStr) -> io::Result<FileStamp> {
    let stream = directory.open_stream(name)?;
    stream.stamp()
}

#[test]
#[ignore = "opt-in native Windows 11 x64 standard-user local NTFS synthetic namespace-flush check"]
fn directory_flush_after_private_namespace_changes() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let directory = PrivateDirectory::open_or_create(&fixture.0, OsStr::new(PRIVATE_NAME))?;
    let pinned_identity = directory.identity()?;

    const PUBLISHED: &[u8] = b"durability publication bytes";
    let published_name = OsStr::new("published.bin");
    {
        let mut stage = directory.stage_new()?;
        stage.write_all(PUBLISHED)?;
        let stamp = stage.publish_new(published_name)?;
        assert_eq!(stamp.size(), PUBLISHED.len() as u64);
    }
    sync_directory(&directory)?;
    assert_eq!(
        directory.read(published_name, 64)?.as_deref(),
        Some(PUBLISHED)
    );

    let moved_name = OsStr::new("moved.bin");
    let published_stamp = fresh_stamp(&directory, published_name)?;
    directory.move_existing_new(published_name, published_stamp, moved_name)?;
    sync_directory(&directory)?;
    assert!(directory.read(published_name, 64)?.is_none());
    assert_eq!(directory.read(moved_name, 64)?.as_deref(), Some(PUBLISHED));
    let moved_stamp = fresh_stamp(&directory, moved_name)?;
    assert_eq!(moved_stamp.identity(), published_stamp.identity());

    directory.retire_existing(moved_name, moved_stamp)?;
    sync_directory(&directory)?;
    assert!(directory.read(moved_name, 64)?.is_none());

    let child_name = OsStr::new("first-child");
    let first_child = directory.open_child(child_name)?;
    let child_identity = first_child.identity()?;
    drop(first_child);
    sync_directory(&directory)?;
    let reopened_child = directory.open_existing_child(child_name)?;
    assert_eq!(reopened_child.identity()?, child_identity);
    assert_eq!(directory.identity()?, pinned_identity);
    Ok(())
}
