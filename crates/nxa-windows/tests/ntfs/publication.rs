//! Two-move primitive visibility and process-crash tests on synthetic NTFS.
//!
//! These exercise the public staging, stream, move and retirement primitives
//! across real child termination at explicit bounded pipe barriers. Recovery
//! decisions compare the parent's verified file identities, never timestamps.
//! This is not namespace durability or a production recovery implementation.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use nxa_windows::ntfs::{FileIdentity, FileStamp, PrivateDirectory, PrivateStream};

use super::Fixture;

const LIVE: &str = "events.jsonl";
const STAGE: &str = "events.stage";
const BACKUP: &str = "events.backup";
const EVIDENCE: &str = "events.evidence";
const OLD: &[u8] = b"old generation committed bytes\n";
const NEW: &[u8] = b"new generation committed bytes after rewrite\n";
const INTRUDER: &[u8] = b"unrelated live entry\n";

const CHILD_PLAN: &str = "NXA_TEST_PUBLICATION_CHILD_PLAN";
const CHILD_FIXTURE: &str = "NXA_TEST_PUBLICATION_CHILD_FIXTURE";
const CHILD_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CHILD_LINE: usize = 256;

const PLAN_BEFORE_FIRST_MOVE: &str = "before-first-move";
const PLAN_AFTER_FIRST_MOVE: &str = "after-first-move";
const PLAN_AFTER_PROMOTION: &str = "after-promotion";

const MARKER_BEFORE_FIRST_MOVE: &str = "NXA-PUBLICATION-CHECKPOINT:before-first-move";
const MARKER_AFTER_FIRST_MOVE: &str = "NXA-PUBLICATION-CHECKPOINT:after-first-move";
const MARKER_AFTER_PROMOTION: &str = "NXA-PUBLICATION-CHECKPOINT:after-promotion";

const TEST_BEFORE_FIRST_MOVE: &str =
    "publication::checkpoint_before_first_move_resumes_matching_moves";
const TEST_AFTER_FIRST_MOVE: &str =
    "publication::checkpoint_after_first_move_promotes_and_reopens_twice";
const TEST_AFTER_PROMOTION: &str =
    "publication::checkpoint_after_promotion_keeps_backup_until_retirement";
const TEST_INTRUDER: &str = "publication::intruder_at_live_blocks_promotion_and_preserves_evidence";
const TEST_SWAPPED_BACKUP: &str = "publication::swapped_backup_is_rejected_and_preserves_evidence";

type ChildRun = fn(&PrivateDirectory) -> io::Result<()>;

fn publish(dir: &PrivateDirectory, name: &str, bytes: &[u8]) -> io::Result<FileStamp> {
    let mut stage = dir.stage_new()?;
    stage.write_all(bytes)?;
    stage.publish_new(OsStr::new(name))
}

fn setup() -> io::Result<(Fixture, PrivateDirectory, FileStamp, FileStamp)> {
    let fixture = Fixture::create()?;
    let dir = PrivateDirectory::open_or_create(&fixture.0, OsStr::new("private"))?;
    let old = publish(&dir, LIVE, OLD)?;
    let new = publish(&dir, STAGE, NEW)?;
    assert_ne!(old.identity(), new.identity());
    assert_only(&fixture.0.join("private"), &[LIVE, STAGE])?;
    Ok((fixture, dir, old, new))
}

fn assert_only(path: &Path, expected: &[&str]) -> io::Result<()> {
    let mut actual = fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    actual.sort_unstable();
    let mut expected: Vec<OsString> = expected.iter().map(|name| OsString::from(*name)).collect();
    expected.sort_unstable();
    assert_eq!(actual, expected);
    Ok(())
}

fn read_all(stream: &PrivateStream) -> io::Result<Vec<u8>> {
    let size = usize::try_from(stream.stamp()?.size())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "fixture too large"))?;
    let mut bytes = vec![0u8; size];
    let mut offset = 0;
    while offset < bytes.len() {
        let read = stream.read_at(&mut bytes[offset..], offset as u64)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "private stream ended before its stamped length",
            ));
        }
        offset += read;
    }
    Ok(bytes)
}

fn inspect(dir: &PrivateDirectory, name: &str) -> io::Result<Option<(FileStamp, Vec<u8>)>> {
    match dir.open_stream(OsStr::new(name)) {
        Ok(stream) => {
            let stamp = stream.stamp()?;
            let bytes = read_all(&stream)?;
            Ok(Some((stamp, bytes)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn verify_twice(
    dir: &PrivateDirectory,
    name: &str,
    expected_identity: FileIdentity,
    expected_bytes: &[u8],
) -> io::Result<FileStamp> {
    let mut last = None;
    for reopen in 0..2 {
        let (stamp, bytes) = inspect(dir, name)?
            .ok_or_else(|| io::Error::other(format!("missing {name} on reopen {reopen}")))?;
        assert_eq!(
            stamp.identity(),
            expected_identity,
            "{name} reopen {reopen}"
        );
        assert!(stamp.has_single_link(), "{name} reopen {reopen}");
        assert_eq!(bytes.as_slice(), expected_bytes, "{name} reopen {reopen}");
        last = Some(stamp);
    }
    Ok(last.expect("two reopens"))
}

fn open_verified(dir: &PrivateDirectory, name: &str, expected: &[u8]) -> io::Result<FileStamp> {
    let (stamp, bytes) = inspect(dir, name)?
        .ok_or_else(|| io::Error::other(format!("child fixture missing {name}")))?;
    if bytes.as_slice() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("child fixture bytes changed for {name}"),
        ));
    }
    Ok(stamp)
}

// The marker is written only after the preceding operation returned. The
// child then blocks on its one-byte stdin pipe until the parent kills it.
fn checkpoint(marker: &str) -> io::Result<()> {
    println!("{marker}");
    io::stdout().flush()?;
    let mut input = io::stdin();
    let mut byte = [0u8; 1];
    match input.read(&mut byte) {
        Ok(0) => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "publication barrier closed",
        )),
        Ok(_) => Err(io::Error::other("publication barrier was released")),
        Err(error) => Err(error),
    }
}

fn child_before_first_move(dir: &PrivateDirectory) -> io::Result<()> {
    open_verified(dir, LIVE, OLD)?;
    open_verified(dir, STAGE, NEW)?;
    checkpoint(MARKER_BEFORE_FIRST_MOVE)
}

fn child_after_first_move(dir: &PrivateDirectory) -> io::Result<()> {
    let old = open_verified(dir, LIVE, OLD)?;
    open_verified(dir, STAGE, NEW)?;
    dir.move_existing_new(OsStr::new(LIVE), old, OsStr::new(BACKUP))?;
    checkpoint(MARKER_AFTER_FIRST_MOVE)
}

fn child_after_promotion(dir: &PrivateDirectory) -> io::Result<()> {
    let old = open_verified(dir, LIVE, OLD)?;
    let new = open_verified(dir, STAGE, NEW)?;
    dir.move_existing_new(OsStr::new(LIVE), old, OsStr::new(BACKUP))?;
    dir.move_existing_new(OsStr::new(STAGE), new, OsStr::new(LIVE))?;
    checkpoint(MARKER_AFTER_PROMOTION)
}

fn maybe_child(plan: &str, run: ChildRun) -> Option<io::Result<()>> {
    let requested = std::env::var_os(CHILD_PLAN)?;
    Some((|| {
        if requested.to_str() != Some(plan) {
            return Err(io::Error::other("unexpected publication child plan"));
        }
        let root = child_root()?;
        let dir = PrivateDirectory::open_existing(&root, OsStr::new("private"))?;
        run(&dir)
    })())
}

fn child_root() -> io::Result<PathBuf> {
    let root = std::env::var_os(CHILD_FIXTURE)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing publication fixture path"))?;
    let temp = std::env::temp_dir();
    if root.parent() != Some(temp.as_path())
        || !root
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with("nxa-ntfs-"))
    {
        return Err(io::Error::other("invalid publication fixture path"));
    }
    Ok(root)
}

fn read_bounded_line(reader: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if reader.read(&mut byte)? == 0 {
            return if line.is_empty() {
                Ok(None)
            } else {
                Ok(Some(line))
            };
        }
        line.push(byte[0]);
        if line.len() > MAX_CHILD_LINE {
            return Err(io::Error::other(
                "publication child output line exceeded its bound",
            ));
        }
        if byte[0] == b'\n' {
            return Ok(Some(line));
        }
    }
}

struct ChildGuard {
    child: Child,
    stdin: Option<ChildStdin>,
    ready: mpsc::Receiver<()>,
    log: Option<JoinHandle<io::Result<()>>>,
}

impl ChildGuard {
    fn wait_checkpoint(&mut self) -> io::Result<()> {
        match self.ready.recv_timeout(CHILD_TIMEOUT) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(io::Error::other("publication child checkpoint timed out"));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(
                    "publication child exited before its checkpoint",
                ));
            }
        }
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!(
                "publication child exited at checkpoint: {status}"
            )));
        }
        Ok(())
    }

    fn terminate(mut self) -> io::Result<()> {
        self.terminate_inner()
    }

    fn terminate_inner(&mut self) -> io::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!(
                "publication child exited before termination: {status}"
            )));
        }
        self.child.kill()?;
        let status = self.child.wait()?;
        if status.success() {
            return Err(io::Error::other("publication child exited cleanly"));
        }
        self.stdin.take();
        match self.log.take() {
            Some(handle) => match handle.join() {
                Ok(result) => result,
                Err(_) => Err(io::Error::other("publication child reader panicked")),
            },
            None => Ok(()),
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        self.stdin.take();
        if let Some(handle) = self.log.take() {
            let _ = handle.join();
        }
    }
}

fn spawn_child(test_name: &str, plan: &str, root: &Path, marker: &str) -> io::Result<ChildGuard> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .env(CHILD_PLAN, plan)
        .env(CHILD_FIXTURE, root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("publication child pipes missing"));
    };
    let marker = marker.to_owned();
    let (send, ready) = mpsc::sync_channel(1);
    let log = thread::spawn(move || -> io::Result<()> {
        let mut reader = BufReader::new(stdout);
        while let Some(line) = read_bounded_line(&mut reader)? {
            let line = String::from_utf8_lossy(&line);
            if line.trim_end_matches(['\r', '\n']).ends_with(&marker) {
                let _ = send.try_send(());
            }
        }
        Ok(())
    });
    Ok(ChildGuard {
        child,
        stdin: Some(stdin),
        ready,
        log: Some(log),
    })
}

#[test]
fn checkpoint_before_first_move_resumes_matching_moves() -> io::Result<()> {
    if let Some(result) = maybe_child(PLAN_BEFORE_FIRST_MOVE, child_before_first_move) {
        return result;
    }
    let (fixture, dir, old, new) = setup()?;
    let mut child = spawn_child(
        TEST_BEFORE_FIRST_MOVE,
        PLAN_BEFORE_FIRST_MOVE,
        &fixture.0,
        MARKER_BEFORE_FIRST_MOVE,
    )?;
    child.wait_checkpoint()?;
    child.terminate()?;

    let live = inspect(&dir, LIVE)?.expect("live file after kill");
    assert_eq!(live.0.identity(), old.identity());
    assert_eq!(live.1.as_slice(), OLD);
    let stage = inspect(&dir, STAGE)?.expect("stage file after kill");
    assert_eq!(stage.0.identity(), new.identity());
    assert_eq!(stage.1.as_slice(), NEW);
    assert!(inspect(&dir, BACKUP)?.is_none());
    assert_only(&fixture.0.join("private"), &[LIVE, STAGE])?;

    // Matching state: live O, stage N, backup absent.
    dir.move_existing_new(OsStr::new(LIVE), live.0, OsStr::new(BACKUP))?;
    dir.move_existing_new(OsStr::new(STAGE), stage.0, OsStr::new(LIVE))?;
    assert_only(&fixture.0.join("private"), &[LIVE, BACKUP])?;

    verify_twice(&dir, LIVE, new.identity(), NEW)?;
    let backup = verify_twice(&dir, BACKUP, old.identity(), OLD)?;
    dir.retire_existing(OsStr::new(BACKUP), backup)?;
    assert!(inspect(&dir, BACKUP)?.is_none());
    verify_twice(&dir, LIVE, new.identity(), NEW)?;
    Ok(())
}

#[test]
fn checkpoint_after_first_move_promotes_and_reopens_twice() -> io::Result<()> {
    if let Some(result) = maybe_child(PLAN_AFTER_FIRST_MOVE, child_after_first_move) {
        return result;
    }
    let (fixture, dir, old, new) = setup()?;
    let mut child = spawn_child(
        TEST_AFTER_FIRST_MOVE,
        PLAN_AFTER_FIRST_MOVE,
        &fixture.0,
        MARKER_AFTER_FIRST_MOVE,
    )?;
    child.wait_checkpoint()?;
    child.terminate()?;

    assert!(inspect(&dir, LIVE)?.is_none());
    let stage = inspect(&dir, STAGE)?.expect("stage file after kill");
    assert_eq!(stage.0.identity(), new.identity());
    assert_eq!(stage.1.as_slice(), NEW);
    let backup = inspect(&dir, BACKUP)?.expect("backup file after kill");
    assert_eq!(backup.0.identity(), old.identity());
    assert_eq!(backup.1.as_slice(), OLD);
    assert_only(&fixture.0.join("private"), &[STAGE, BACKUP])?;

    // Matching state: live absent, stage N, backup O.
    dir.move_existing_new(OsStr::new(STAGE), stage.0, OsStr::new(LIVE))?;
    assert_only(&fixture.0.join("private"), &[LIVE, BACKUP])?;

    verify_twice(&dir, LIVE, new.identity(), NEW)?;
    let backup = verify_twice(&dir, BACKUP, old.identity(), OLD)?;
    dir.retire_existing(OsStr::new(BACKUP), backup)?;
    assert!(inspect(&dir, BACKUP)?.is_none());
    verify_twice(&dir, LIVE, new.identity(), NEW)?;
    Ok(())
}

#[test]
fn checkpoint_after_promotion_keeps_backup_until_retirement() -> io::Result<()> {
    if let Some(result) = maybe_child(PLAN_AFTER_PROMOTION, child_after_promotion) {
        return result;
    }
    let (fixture, dir, old, new) = setup()?;
    let mut child = spawn_child(
        TEST_AFTER_PROMOTION,
        PLAN_AFTER_PROMOTION,
        &fixture.0,
        MARKER_AFTER_PROMOTION,
    )?;
    child.wait_checkpoint()?;
    child.terminate()?;

    assert!(inspect(&dir, STAGE)?.is_none());
    let live = inspect(&dir, LIVE)?.expect("promoted live file after kill");
    assert_eq!(live.0.identity(), new.identity());
    assert_eq!(live.1.as_slice(), NEW);
    let backup = inspect(&dir, BACKUP)?.expect("retained backup after kill");
    assert_eq!(backup.0.identity(), old.identity());
    assert_eq!(backup.1.as_slice(), OLD);
    assert_only(&fixture.0.join("private"), &[LIVE, BACKUP])?;

    // Matching state: live N, stage absent, backup O. Keep O until commit.
    verify_twice(&dir, LIVE, new.identity(), NEW)?;
    let backup = verify_twice(&dir, BACKUP, old.identity(), OLD)?;
    dir.retire_existing(OsStr::new(BACKUP), backup)?;
    assert!(inspect(&dir, BACKUP)?.is_none());
    verify_twice(&dir, LIVE, new.identity(), NEW)?;
    Ok(())
}

#[test]
fn intruder_at_live_blocks_promotion_and_preserves_evidence() -> io::Result<()> {
    if let Some(result) = maybe_child(PLAN_AFTER_FIRST_MOVE, child_after_first_move) {
        return result;
    }
    let (fixture, dir, old, new) = setup()?;
    let mut child = spawn_child(
        TEST_INTRUDER,
        PLAN_AFTER_FIRST_MOVE,
        &fixture.0,
        MARKER_AFTER_FIRST_MOVE,
    )?;
    child.wait_checkpoint()?;
    child.terminate()?;
    assert!(inspect(&dir, LIVE)?.is_none());
    let stage = inspect(&dir, STAGE)?.expect("stage file after kill");
    assert_eq!(stage.0.identity(), new.identity());
    let backup = inspect(&dir, BACKUP)?.expect("backup file after kill");
    assert_eq!(backup.0.identity(), old.identity());

    let intruder = publish(&dir, LIVE, INTRUDER)?;
    assert_ne!(intruder.identity(), old.identity());
    assert_ne!(intruder.identity(), new.identity());
    let live = inspect(&dir, LIVE)?.expect("intruder at live");
    assert_eq!(live.0.identity(), intruder.identity());
    assert_eq!(live.1.as_slice(), INTRUDER);
    assert_only(&fixture.0.join("private"), &[LIVE, STAGE, BACKUP])?;

    // Unknown occupant: refuse promotion and both stale retirement attempts.
    let error = dir
        .move_existing_new(OsStr::new(STAGE), stage.0, OsStr::new(LIVE))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    let error = dir.retire_existing(OsStr::new(LIVE), old).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    let error = dir
        .retire_existing(OsStr::new(BACKUP), stage.0)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");

    verify_twice(&dir, LIVE, intruder.identity(), INTRUDER)?;
    verify_twice(&dir, STAGE, new.identity(), NEW)?;
    verify_twice(&dir, BACKUP, old.identity(), OLD)?;
    assert_only(&fixture.0.join("private"), &[LIVE, STAGE, BACKUP])?;
    Ok(())
}

#[test]
fn swapped_backup_is_rejected_and_preserves_evidence() -> io::Result<()> {
    if let Some(result) = maybe_child(PLAN_AFTER_FIRST_MOVE, child_after_first_move) {
        return result;
    }
    let (fixture, dir, old, new) = setup()?;
    let mut child = spawn_child(
        TEST_SWAPPED_BACKUP,
        PLAN_AFTER_FIRST_MOVE,
        &fixture.0,
        MARKER_AFTER_FIRST_MOVE,
    )?;
    child.wait_checkpoint()?;
    child.terminate()?;
    assert!(inspect(&dir, LIVE)?.is_none());

    let private = fixture.0.join("private");
    fs::rename(private.join(BACKUP), private.join(EVIDENCE))?;
    let swapped = publish(&dir, BACKUP, OLD)?;
    assert_ne!(swapped.identity(), old.identity());
    assert_ne!(swapped.identity(), new.identity());
    // Same bytes and last-write time as OLD do not make this the old object.
    let original = fs::metadata(private.join(EVIDENCE))?;
    let swapped_file = fs::OpenOptions::new()
        .write(true)
        .open(private.join(BACKUP))?;
    swapped_file.set_times(fs::FileTimes::new().set_modified(original.modified()?))?;
    drop(swapped_file);

    let moved = inspect(&dir, EVIDENCE)?.expect("displaced old file");
    assert_eq!(moved.0.identity(), old.identity());
    assert_eq!(moved.1.as_slice(), OLD);
    let backup = inspect(&dir, BACKUP)?.expect("swapped backup");
    assert_eq!(backup.1.as_slice(), OLD);
    assert_ne!(backup.0.identity(), old.identity());
    assert_ne!(backup.0.identity(), new.identity());
    let stage = inspect(&dir, STAGE)?.expect("stage file");
    assert_eq!(stage.0.identity(), new.identity());
    assert_eq!(stage.1.as_slice(), NEW);
    assert_only(&private, &[STAGE, BACKUP, EVIDENCE])?;

    // Swapped backup is not O: stop without promoting, retiring or unlinking.
    let error = dir.retire_existing(OsStr::new(BACKUP), old).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    let error = dir
        .move_existing_new(OsStr::new(BACKUP), old, OsStr::new("events.quarantine"))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    assert!(inspect(&dir, LIVE)?.is_none());

    verify_twice(&dir, STAGE, new.identity(), NEW)?;
    verify_twice(&dir, BACKUP, swapped.identity(), OLD)?;
    verify_twice(&dir, EVIDENCE, old.identity(), OLD)?;
    assert_only(&private, &[STAGE, BACKUP, EVIDENCE])?;
    Ok(())
}
