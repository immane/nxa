use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::super::{APP_ROOT, AppData, CheckoutMode, CoordinatedV6, V6_STORE};
use super::{Fixture, checkout_fixture, names, storage_error};
use crate::ntfs::FileIdentity;

const CHECKOUT_GUARD: &str = "checkout.lock";
const CHILD_FIXTURE: &str = "NXA_TEST_APP_DATA_COORDINATION_FIXTURE";
const CHILD_MODE: &str = "NXA_TEST_APP_DATA_COORDINATION_MODE";
const CHILD_READY: &str = "NXA-APP-DATA-COORDINATION-CHECKPOINT";
const CHILD_TIMEOUT: Duration = Duration::from_secs(15);
const CHILD_TEST: &str = "app_data::tests::coordination::coordinate_guard_coordinates_child_process_and_is_released_on_termination";

fn os_string(value: &str) -> std::ffi::OsString {
    std::ffi::OsString::from(value)
}

fn checkout_path(base: &Path, key: &str) -> PathBuf {
    base.join(APP_ROOT).join("sessions").join(key)
}

fn open_normal(base: &Path, project: &Path) -> io::Result<CoordinatedV6> {
    AppData::bind_checkout_at(base, project)?
        .open_managed_v6()?
        .coordinate(CheckoutMode::Normal)
}

fn open_inspect(base: &Path, project: &Path) -> io::Result<CoordinatedV6> {
    AppData::bind_checkout_at(base, project)?
        .inspect_existing()?
        .coordinate(CheckoutMode::Inspect)
}

fn open_maintenance(base: &Path, project: &Path) -> io::Result<CoordinatedV6> {
    AppData::bind_checkout_at(base, project)?
        .inspect_existing()?
        .coordinate(CheckoutMode::Maintenance)
}

fn seed_normal(base: &Path, project: &Path) -> io::Result<(String, FileIdentity, PathBuf)> {
    let binding = AppData::bind_checkout_at(base, project)?;
    let key = binding.storage_key.clone();
    let managed = binding.open_managed_v6()?;
    let directory_id = managed.v6_directory().identity()?;
    let coordinated = managed.coordinate(CheckoutMode::Normal)?;
    assert!(matches!(coordinated.mode(), CheckoutMode::Normal));
    assert_eq!(coordinated.checkout_key(), key);
    assert_eq!(coordinated.directory().identity()?, directory_id);
    let guard = checkout_path(base, &key)
        .join(V6_STORE)
        .join(CHECKOUT_GUARD);
    assert_eq!(fs::metadata(&guard)?.len(), 0);
    Ok((key, directory_id, guard))
}

#[test]
fn normal_coordinations_share_the_checkout_guard() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    let key = binding.storage_key.clone();
    let managed = binding.open_managed_v6()?;
    let directory_id = managed.v6_directory().identity()?;
    let first = managed.coordinate(CheckoutMode::Normal)?;
    assert!(matches!(first.mode(), CheckoutMode::Normal));
    assert_eq!(first.checkout_key(), key);
    assert_eq!(first.directory().identity()?, directory_id);

    let second = open_normal(&base, &project)?;
    assert!(matches!(second.mode(), CheckoutMode::Normal));
    assert_eq!(second.checkout_key(), key);
    assert_eq!(second.directory().identity()?, directory_id);

    let checkout = checkout_path(&base, &key);
    let v6 = checkout.join(V6_STORE);
    assert_eq!(names(&checkout)?, vec![os_string(V6_STORE)]);
    assert_eq!(names(&v6)?, vec![os_string(CHECKOUT_GUARD)]);
    assert_eq!(fs::metadata(v6.join(CHECKOUT_GUARD))?.len(), 0);

    drop(first);
    assert_eq!(
        storage_error(open_maintenance(&base, &project)).kind(),
        io::ErrorKind::WouldBlock
    );
    drop(second);
    let exclusive = open_maintenance(&base, &project)?;
    assert!(matches!(exclusive.mode(), CheckoutMode::Maintenance));
    assert_eq!(exclusive.checkout_key(), key);
    assert_eq!(exclusive.directory().identity()?, directory_id);
    Ok(())
}

#[test]
fn inspect_coordinates_as_a_shared_existing_reader() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let (key, directory_id, _) = seed_normal(&base, &project)?;
    let normal = open_normal(&base, &project)?;
    let inspected = open_inspect(&base, &project)?;
    assert!(matches!(inspected.mode(), CheckoutMode::Inspect));
    assert_eq!(inspected.checkout_key(), key);
    assert_eq!(inspected.directory().identity()?, directory_id);

    assert_eq!(
        storage_error(open_maintenance(&base, &project)).kind(),
        io::ErrorKind::WouldBlock
    );
    drop(inspected);
    assert_eq!(
        storage_error(open_maintenance(&base, &project)).kind(),
        io::ErrorKind::WouldBlock
    );
    drop(normal);

    let exclusive = open_maintenance(&base, &project)?;
    assert_eq!(
        storage_error(open_inspect(&base, &project)).kind(),
        io::ErrorKind::WouldBlock
    );
    drop(exclusive);
    let shared = open_inspect(&base, &project)?;
    assert!(matches!(shared.mode(), CheckoutMode::Inspect));
    Ok(())
}

#[test]
fn maintenance_coordination_is_exclusive_with_an_existing_guard() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let (key, directory_id, _) = seed_normal(&base, &project)?;
    let maintenance = open_maintenance(&base, &project)?;
    assert!(matches!(maintenance.mode(), CheckoutMode::Maintenance));
    assert_eq!(maintenance.checkout_key(), key);
    assert_eq!(maintenance.directory().identity()?, directory_id);

    assert_eq!(
        storage_error(open_normal(&base, &project)).kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        storage_error(open_inspect(&base, &project)).kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        storage_error(open_maintenance(&base, &project)).kind(),
        io::ErrorKind::WouldBlock
    );
    drop(maintenance);
    let normal = open_normal(&base, &project)?;
    assert!(matches!(normal.mode(), CheckoutMode::Normal));
    Ok(())
}

#[test]
fn coordinate_modes_do_not_create_a_missing_guard() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    let key = binding.storage_key.clone();
    let managed = binding.open_managed_v6()?;
    let directory_id = managed.v6_directory().identity()?;
    drop(managed);
    let checkout = checkout_path(&base, &key);
    let v6 = checkout.join(V6_STORE);
    assert_eq!(names(&checkout)?, vec![os_string(V6_STORE)]);
    assert!(names(&v6)?.is_empty());

    let inspected = binding.inspect_existing()?;
    assert_eq!(inspected.v6_directory().identity()?, directory_id);
    assert_eq!(
        storage_error(inspected.coordinate(CheckoutMode::Inspect)).kind(),
        io::ErrorKind::NotFound
    );
    assert!(names(&v6)?.is_empty());
    assert!(!v6.join(CHECKOUT_GUARD).try_exists()?);

    let managed = binding.open_managed_v6()?;
    assert_eq!(
        storage_error(managed.coordinate(CheckoutMode::Maintenance)).kind(),
        io::ErrorKind::NotFound
    );
    assert!(names(&v6)?.is_empty());
    assert!(!v6.join(CHECKOUT_GUARD).try_exists()?);
    assert_eq!(names(&checkout)?, vec![os_string(V6_STORE)]);

    let normal = open_normal(&base, &project)?;
    assert_eq!(names(&v6)?, vec![os_string(CHECKOUT_GUARD)]);
    drop(normal);
    Ok(())
}

#[test]
fn normal_coordination_uses_the_v6_guard_without_legacy_locks() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let key = AppData::bind_checkout_at(&base, &project)?
        .storage_key
        .clone();
    let coordinated = open_normal(&base, &project)?;
    assert_eq!(coordinated.checkout_key(), key);
    let checkout = checkout_path(&base, &key);
    let v6 = checkout.join(V6_STORE);
    assert_eq!(names(&checkout)?, vec![os_string(V6_STORE)]);
    assert_eq!(names(&v6)?, vec![os_string(CHECKOUT_GUARD)]);
    assert!(!checkout.join("owner").try_exists()?);
    assert!(!checkout.join("NXA.LCK").try_exists()?);
    assert!(!v6.join("owner").try_exists()?);
    assert!(!v6.join("NXA.LCK").try_exists()?);
    assert_eq!(fs::metadata(v6.join(CHECKOUT_GUARD))?.len(), 0);

    drop(coordinated);
    assert_eq!(names(&v6)?, vec![os_string(CHECKOUT_GUARD)]);
    let exclusive = open_maintenance(&base, &project)?;
    assert!(matches!(exclusive.mode(), CheckoutMode::Maintenance));
    Ok(())
}

#[test]
fn coordinate_revalidates_checkout_layout_changed_after_binding() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    let key = binding.storage_key.clone();
    let managed = binding.open_managed_v6()?;
    let checkout = checkout_path(&base, &key);
    let unexpected = checkout.join("unexpected.txt");
    fs::write(&unexpected, b"changed after binding")?;
    let changed_before = names(&checkout)?;

    let error = storage_error(managed.coordinate(CheckoutMode::Normal));
    assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
    assert!(error.to_string().contains("back up"), "{error}");
    assert_eq!(names(&checkout)?, changed_before);
    assert_eq!(fs::read(&unexpected)?, b"changed after binding");
    assert!(!checkout.join(V6_STORE).join(CHECKOUT_GUARD).try_exists()?);
    Ok(())
}

#[test]
fn independent_checkouts_coordinate_with_independent_guards() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let base = fixture.0.join("Local App Data");
    let one = fixture.0.join("project-one");
    let two = fixture.0.join("project-two");
    for path in [&base, &one, &two] {
        fs::create_dir(path)?;
    }
    let (key_one, id_one, guard_one) = seed_normal(&base, &one)?;
    let (key_two, id_two, guard_two) = seed_normal(&base, &two)?;
    assert_ne!(key_one, key_two);
    assert_ne!(id_one, id_two);
    assert_ne!(guard_one, guard_two);

    let first = open_maintenance(&base, &one)?;
    assert!(matches!(first.mode(), CheckoutMode::Maintenance));
    assert_eq!(first.checkout_key(), key_one);
    assert_eq!(first.directory().identity()?, id_one);
    let second = open_maintenance(&base, &two)?;
    assert!(matches!(second.mode(), CheckoutMode::Maintenance));
    assert_eq!(second.checkout_key(), key_two);
    assert_eq!(second.directory().identity()?, id_two);

    assert_eq!(
        storage_error(open_normal(&base, &one)).kind(),
        io::ErrorKind::WouldBlock
    );
    drop(second);
    let normal_two = open_normal(&base, &two)?;
    assert!(matches!(normal_two.mode(), CheckoutMode::Normal));
    assert_eq!(normal_two.checkout_key(), key_two);
    assert_eq!(normal_two.directory().identity()?, id_two);
    Ok(())
}

#[test]
fn coordinated_v6_pins_project_and_checkout_after_binding_drops() -> io::Result<()> {
    let (fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    let checkout = checkout_path(&base, &binding.storage_key);
    let coordinated = binding
        .open_managed_v6()?
        .coordinate(CheckoutMode::Normal)?;
    drop(binding);
    assert!(fs::rename(&project, fixture.0.join("moved-project")).is_err());
    assert!(fs::rename(&checkout, checkout.with_file_name("moved")).is_err());
    drop(coordinated);
    fs::rename(&project, fixture.0.join("moved-project"))?;
    fs::rename(&checkout, checkout.with_file_name("moved"))?;
    Ok(())
}

fn maybe_child() -> Option<io::Result<()>> {
    std::env::var_os(CHILD_FIXTURE)?;
    Some(child_coordination())
}

fn child_root() -> io::Result<PathBuf> {
    let root = std::env::var_os(CHILD_FIXTURE)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing coordination fixture path"))?;
    let temp = std::env::temp_dir();
    if root.parent() != Some(temp.as_path())
        || !root
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with("nxa-app-data-"))
    {
        return Err(io::Error::other("invalid coordination fixture path"));
    }
    Ok(root)
}

fn child_coordination() -> io::Result<()> {
    let root = child_root()?;
    let mode = std::env::var(CHILD_MODE)
        .map_err(|_| io::Error::other("missing coordination child mode"))?;
    let selected = match mode.as_str() {
        "normal" => CheckoutMode::Normal,
        "maintenance" => CheckoutMode::Maintenance,
        _ => return Err(io::Error::other("invalid coordination child mode")),
    };
    let base = root.join("local");
    let project = root.join("checkout");
    let binding = AppData::bind_checkout_at(&base, &project)?;
    let key = binding.storage_key.clone();
    let coordinated = binding.open_managed_v6()?.coordinate(selected)?;
    drop(binding);
    if coordinated.checkout_key() != key {
        return Err(io::Error::other("coordination child checkout key changed"));
    }
    let mode_matches = match mode.as_str() {
        "normal" => matches!(coordinated.mode(), CheckoutMode::Normal),
        "maintenance" => matches!(coordinated.mode(), CheckoutMode::Maintenance),
        _ => false,
    };
    if !mode_matches {
        return Err(io::Error::other("coordination child mode changed"));
    }
    println!("{CHILD_READY}");
    io::stdout().flush()?;
    let mut byte = [0u8; 1];
    match io::stdin().read(&mut byte) {
        Ok(0) => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "coordination barrier closed",
        )),
        Ok(_) => Err(io::Error::other("coordination barrier released")),
        Err(error) => Err(error),
    }
}

struct CoordinationChild {
    child: Child,
    stdin: Option<ChildStdin>,
    ready: mpsc::Receiver<()>,
    log: Option<JoinHandle<io::Result<()>>>,
}

impl CoordinationChild {
    fn wait_ready(&mut self) -> io::Result<()> {
        match self.ready.recv_timeout(CHILD_TIMEOUT) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(io::Error::other("coordination child barrier timed out"));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(
                    "coordination child exited before its barrier",
                ));
            }
        }
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!(
                "coordination child exited at its barrier: {status}"
            )));
        }
        Ok(())
    }

    fn terminate(mut self) -> io::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!(
                "coordination child exited before termination: {status}"
            )));
        }
        self.child.kill()?;
        let status = self.child.wait()?;
        if status.success() {
            return Err(io::Error::other("coordination child exited cleanly"));
        }
        self.stdin.take();
        match self.log.take() {
            Some(handle) => match handle.join() {
                Ok(result) => result,
                Err(_) => Err(io::Error::other("coordination child reader panicked")),
            },
            None => Ok(()),
        }
    }
}

impl Drop for CoordinationChild {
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

fn spawn_child(mode: &str, root: &Path) -> io::Result<CoordinationChild> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
        .env(CHILD_FIXTURE, root)
        .env(CHILD_MODE, mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("coordination child pipes missing"));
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
    Ok(CoordinationChild {
        child,
        stdin: Some(stdin),
        ready,
        log: Some(log),
    })
}

#[test]
fn coordinate_guard_coordinates_child_process_and_is_released_on_termination() -> io::Result<()> {
    if let Some(result) = maybe_child() {
        return result;
    }

    for mode in ["normal", "maintenance"] {
        let fixture = Fixture::new()?;
        let base = fixture.0.join("local");
        let project = fixture.0.join("checkout");
        fs::create_dir(&base)?;
        fs::create_dir(&project)?;
        let (key, directory_id, guard) = seed_normal(&base, &project)?;

        let mut child = spawn_child(mode, &fixture.0)?;
        child.wait_ready()?;
        if mode == "normal" {
            let shared = open_normal(&base, &project)?;
            assert!(matches!(shared.mode(), CheckoutMode::Normal));
            assert_eq!(shared.checkout_key(), key);
            assert_eq!(shared.directory().identity()?, directory_id);
            let inspected = open_inspect(&base, &project)?;
            assert!(matches!(inspected.mode(), CheckoutMode::Inspect));
            drop(inspected);
            let error = storage_error(open_maintenance(&base, &project));
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
            drop(shared);
        } else {
            let error = storage_error(open_normal(&base, &project));
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
            let error = storage_error(open_inspect(&base, &project));
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
            let error = storage_error(open_maintenance(&base, &project));
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
        }

        child.terminate()?;
        assert_eq!(fs::metadata(&guard)?.len(), 0);
        let reopened = open_maintenance(&base, &project)?;
        assert!(matches!(reopened.mode(), CheckoutMode::Maintenance));
        assert_eq!(reopened.checkout_key(), key);
        assert_eq!(reopened.directory().identity()?, directory_id);
        drop(reopened);
        let shared = open_normal(&base, &project)?;
        assert!(matches!(shared.mode(), CheckoutMode::Normal));
        assert_eq!(shared.checkout_key(), key);
        drop(shared);
        eprintln!("app-data coordination: {mode} child barrier and termination confirmed");
    }
    Ok(())
}
