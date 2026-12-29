use super::*;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const CHILD_FIXTURE: &str = "NXA_TEST_WINDOWS_HISTORY_CHILD";
const CHILD_MODE: &str = "NXA_TEST_WINDOWS_HISTORY_MODE";
const CHILD_READY: &str = "NXA-WINDOWS-HISTORY-CHECKPOINT";
const CHILD_TIMEOUT: Duration = Duration::from_secs(15);
const FIXTURE_PREFIX: &str = "nxa-windows-history-";

fn valid_fixture_name(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let Some(rest) = name.strip_prefix(FIXTURE_PREFIX) else {
        return false;
    };
    let Some((pid, counter)) = rest.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && !counter.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && counter.bytes().all(|byte| byte.is_ascii_digit())
}

/// Return the parent's fixture when this process was spawned as a test child.
///
/// Only the parent owns cleanup of the shared temporary directory.
pub(super) fn fixture() -> io::Result<Option<(std::mem::ManuallyDrop<Fixture>, String)>> {
    let Some(root) = std::env::var_os(CHILD_FIXTURE) else {
        return Ok(None);
    };
    let root = PathBuf::from(root);
    let temp = std::env::temp_dir();
    if root.parent() != Some(temp.as_path()) || !root.file_name().is_some_and(valid_fixture_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Windows history fixture path",
        ));
    }
    let mode = std::env::var(CHILD_MODE)
        .map_err(|_| io::Error::other("missing Windows history child mode"))?;
    Ok(Some((std::mem::ManuallyDrop::new(Fixture { root }), mode)))
}

/// Signal the parent's checkpoint, then hold the child until parent exit.
pub(super) fn ready() -> io::Result<()> {
    println!("{CHILD_READY}");
    io::stdout().flush()?;
    let mut input = io::stdin();
    let mut byte = [0u8; 1];
    loop {
        match input.read(&mut byte) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected Windows history child stdin",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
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
                return Err(io::Error::other(
                    "Windows history child checkpoint timed out",
                ));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(
                    "Windows history child exited before its checkpoint",
                ));
            }
        }
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!(
                "Windows history child exited at its checkpoint: {status}"
            )));
        }
        Ok(())
    }

    fn terminate(mut self) -> io::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!(
                "Windows history child exited before termination: {status}"
            )));
        }
        self.child.kill()?;
        let status = self.child.wait()?;
        if status.success() {
            return Err(io::Error::other(
                "Windows history child exited cleanly before termination",
            ));
        }
        self.stdin.take();
        match self.log.take() {
            Some(handle) => match handle.join() {
                Ok(result) => result,
                Err(_) => Err(io::Error::other(
                    "Windows history child output reader panicked",
                )),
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

fn spawn_child(test_name: &str, mode: &str, root: &Path) -> io::Result<ChildGuard> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .env(CHILD_FIXTURE, root)
        .env(CHILD_MODE, mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other(
            "Windows history child stdin or stdout pipe missing",
        ));
    };
    let (send, ready) = mpsc::sync_channel(1);
    let log = thread::spawn(move || -> io::Result<()> {
        for line in BufReader::new(stdout).lines() {
            let line = line?;
            if line.ends_with(CHILD_READY) {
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

/// Run `during` in the parent while an exact child test blocks at its barrier.
pub(super) fn run(
    fixture: &Fixture,
    test_name: &str,
    mode: &str,
    during: impl FnOnce() -> TestResult,
) -> TestResult {
    let mut child = spawn_child(test_name, mode, &fixture.root)?;
    child.wait_checkpoint()?;
    let outcome = during();
    let terminated = child.terminate();
    outcome?;
    terminated?;
    Ok(())
}
