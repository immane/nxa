use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> io::Result<Self> {
        for _ in 0..32 {
            let path = std::env::temp_dir().join(format!(
                "nxa-app-data-{}-{}",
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
            eprintln!("Windows app-data fixture cleanup failed: {error}");
        }
    }
}

fn assert_overlap(result: io::Result<AppData>) {
    let error = result.err().expect("expected project overlap refusal");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), project_overlap().to_string());
}

#[test]
fn windows_known_folder_opens_without_provisioning_app_data() -> io::Result<()> {
    // The only test that queries the real Known Folder. Read directory
    // metadata only; never open or create the real nxa app-data directory.
    BoundRoot::open(&known_local_app_data()?)?;
    eprintln!("app data: current-user Local AppData bound without provisioning");
    Ok(())
}

#[test]
fn project_history_is_exclusive_and_does_not_follow_the_default_project_label() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let base = fixture.0.join("local");
    let one = fixture.0.join("project-one");
    let two = fixture.0.join("project-two");
    for path in [&base, &one, &two] {
        fs::create_dir(path)?;
    }
    let (first, lease) = AppData::open_project_sessions_at(&base, &one)?;
    assert!(AppData::open_project_sessions_at(&base, &one).is_err());
    let (second, _other_lease) = AppData::open_project_sessions_at(&base, &two)?;
    let first_identity = first.identity()?;
    assert_ne!(first_identity, second.identity()?);
    drop((first, lease));
    let target = fixture.0.join("renamed-project");
    fs::rename(one, &target)?;
    let (reopened, _lease) = AppData::open_project_sessions_at(&base, &target)?;
    assert_eq!(reopened.identity()?, first_identity);
    Ok(())
}

#[test]
fn app_areas_are_lazy_distinct_and_keep_their_ancestry_bound() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let base = fixture.0.join("Local App Data");
    fs::create_dir(&base)?;
    // A sibling with a similar spelling is not an overlap.
    let project = base.join("nxa-checkout");
    fs::create_dir(&project)?;
    let storage = AppData::open_at(&base, &project)?;
    let root = base.join(APP_ROOT);
    assert_eq!(fs::read_dir(&root)?.count(), 0);
    let config = storage.open_area(AppDataArea::Config)?;
    assert_eq!(fs::read_dir(&root)?.count(), 1);
    let sessions = storage.open_area(AppDataArea::Sessions)?;
    let logs = storage.open_area(AppDataArea::Logs)?;
    let (webview, profile) = storage.open_webview_profile()?;
    assert_eq!(
        BoundRoot::open(&profile)?.identity(),
        webview.identity()?,
        "the named profile refers to the held private directory"
    );
    drop(storage);
    assert!(fs::rename(&root, base.join("renamed")).is_err());

    // Use the same leaf in four independently writable areas.
    let name = OsStr::new("state");
    let mut config_writer = config.try_writer()?;
    let mut session_writer = sessions.try_writer()?;
    config_writer.create_new(name, b"synthetic configuration")?;
    session_writer.create_new(name, b"synthetic session")?;
    assert_eq!(logs.read(name, 64)?, None);
    assert_eq!(webview.read(name, 64)?, None);
    logs.try_writer()?.create_new(name, b"synthetic log")?;
    webview
        .try_writer()?
        .create_new(name, b"synthetic web data")?;
    assert_eq!(
        fs::read(root.join(r"config\state"))?,
        b"synthetic configuration"
    );
    assert_eq!(
        fs::read(root.join(r"sessions\state"))?,
        b"synthetic session"
    );
    assert_eq!(fs::read(root.join(r"logs\state"))?, b"synthetic log");
    assert_eq!(
        fs::read(root.join(r"webview\state"))?,
        b"synthetic web data"
    );
    drop(config_writer);
    drop(session_writer);
    drop((config, sessions, logs, webview));
    fs::rename(&root, base.join("renamed"))?;
    Ok(())
}

#[test]
fn overlap_is_refused_in_both_directions_before_creating_any_area() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let base = fixture.0.join("Local");
    fs::create_dir(&base)?;
    for project in [&fixture.0, &base] {
        assert_overlap(AppData::open_at(&base, project));
        assert!(!base.join(APP_ROOT).exists());
    }
    let project = fixture.0.join("checkout");
    fs::create_dir(&project)?;
    let storage = AppData::open_at(&base, &project)?;
    let root = base.join("NXA");
    let nested = root.join("nested");
    fs::create_dir(&nested)?;
    assert_overlap(AppData::open_at(&base, &root));
    assert_overlap(AppData::open_at(&base, &nested));
    assert_eq!(fs::read_dir(root)?.count(), 1);
    drop(storage);
    Ok(())
}

#[test]
fn redirected_root_and_area_are_refused_without_writing_to_their_targets() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let base = fixture.0.join("Local");
    let project = fixture.0.join("checkout");
    fs::create_dir(&base)?;
    fs::create_dir(&project)?;
    let redirected = base.join("other");
    fs::create_dir(&redirected)?;
    make_junction(&base, APP_ROOT, "other")?;
    let refused = AppData::open_at(&base, &project);
    fs::remove_dir(base.join(APP_ROOT))?;
    assert_denied(refused);

    let app = AppData::open_at(&base, &project)?;
    let root = base.join(APP_ROOT);
    make_junction(&root, "logs", r"..\other")?;
    let refused = app.open_area(AppDataArea::Logs);
    fs::remove_dir(root.join("logs"))?;
    assert_denied(refused);
    assert_eq!(fs::read_dir(redirected)?.count(), 0);
    Ok(())
}

fn make_junction(parent: &Path, name: &str, target: &str) -> io::Result<()> {
    let windows = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("SystemRoot unavailable"))?;
    let status = Command::new(windows.join(r"System32\cmd.exe"))
        .args(["/d", "/c", "mklink", "/j", name, target])
        .current_dir(parent)
        .status()?;
    assert!(status.success(), "junction fixture creation failed");
    Ok(())
}

fn assert_denied<T>(refused: io::Result<T>) {
    let error = refused.err().expect("expected app-data junction refusal");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
}

fn checkout_fixture() -> io::Result<(Fixture, PathBuf, PathBuf)> {
    let fixture = Fixture::new()?;
    let base = fixture.0.join("Local App Data");
    let project = fixture.0.join("checkout");
    fs::create_dir(&base)?;
    fs::create_dir(&project)?;
    Ok((fixture, base, project))
}

fn names(path: &Path) -> io::Result<Vec<OsString>> {
    let mut names = fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort_unstable();
    Ok(names)
}

fn storage_error<T>(result: io::Result<T>) -> io::Error {
    result.err().expect("expected private storage refusal")
}

fn empty_checkout(base: &Path, project: &Path) -> io::Result<(CheckoutBinding, PathBuf)> {
    let binding = AppData::bind_checkout_at(base, project)?;
    let app = PrivateDirectory::open_or_create(base, OsStr::new(APP_ROOT))?;
    let sessions = app.open_child(OsStr::new("sessions"))?;
    let checkout = sessions.open_child(OsStr::new(&binding.storage_key))?;
    let path = base
        .join(APP_ROOT)
        .join("sessions")
        .join(&binding.storage_key);
    drop(checkout);
    drop(sessions);
    drop(app);
    Ok((binding, path))
}

#[test]
fn checkout_binding_splits_identity_from_legacy_owner_and_inspects_without_creating()
-> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    assert!(!base.join(APP_ROOT).try_exists()?);
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::NotFound
    );
    assert!(!base.join(APP_ROOT).try_exists()?);

    let checkout_path = base
        .join(APP_ROOT)
        .join("sessions")
        .join(&binding.storage_key);
    let created = binding.open_managed_v6()?;
    let checkout_id = created.checkout_identity()?;
    let v6_id = created.v6_directory().identity()?;
    assert_eq!(names(&checkout_path)?, vec![OsString::from(V6_STORE)]);
    assert!(!checkout_path.join("owner").try_exists()?);
    assert!(!checkout_path.join(V6_STORE).join("NXA.LCK").try_exists()?);
    assert_eq!(names(&base)?, vec![OsString::from(APP_ROOT)]);
    drop(created);

    let reopened = AppData::bind_checkout_at(&base, &project)?;
    let inspected = reopened.inspect_existing()?;
    assert_eq!(inspected.checkout_identity()?, checkout_id);
    assert_eq!(inspected.v6_directory().identity()?, v6_id);
    assert_eq!(names(&checkout_path)?, vec![OsString::from(V6_STORE)]);
    assert!(!checkout_path.join(V6_STORE).join("NXA.LCK").try_exists()?);
    Ok(())
}

#[test]
fn inspect_existing_never_creates_partial_private_hierarchy_or_v6() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(names(&base)?, Vec::<OsString>::new());

    let app_path = base.join(APP_ROOT);
    let app = PrivateDirectory::open_or_create(&base, OsStr::new(APP_ROOT))?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(names(&app_path)?, Vec::<OsString>::new());

    let sessions_path = app_path.join("sessions");
    let sessions = app.open_child(OsStr::new("sessions"))?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(names(&sessions_path)?, Vec::<OsString>::new());

    let checkout_path = sessions_path.join(&binding.storage_key);
    let checkout = sessions.open_child(OsStr::new(&binding.storage_key))?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(names(&checkout_path)?, Vec::<OsString>::new());

    let desktop = checkout.open_child(OsStr::new(DESKTOP_VIEW))?;
    drop(desktop);
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(names(&checkout_path)?, vec![OsString::from(DESKTOP_VIEW)]);
    assert!(!checkout_path.join(V6_STORE).try_exists()?);
    drop(checkout);
    drop(sessions);
    drop(app);
    Ok(())
}

#[test]
fn legacy_and_unknown_checkout_entries_fail_closed_without_creating_v6() -> io::Result<()> {
    for entry in ["owner", "initial-6161.json", "unknown.txt"] {
        let (_fixture, base, project) = checkout_fixture()?;
        let (binding, checkout_path) = empty_checkout(&base, &project)?;
        let (sentinel, expected) = if entry == "owner" {
            let owner = PrivateDirectory::open_or_create(&checkout_path, OsStr::new("owner"))?;
            owner
                .try_writer()?
                .create_new(OsStr::new("sentinel"), b"legacy owner")?;
            drop(owner);
            (
                checkout_path.join("owner").join("sentinel"),
                b"legacy owner".as_slice(),
            )
        } else {
            let path = checkout_path.join(entry);
            fs::write(&path, b"legacy history")?;
            (path, b"legacy history".as_slice())
        };
        let before = names(&checkout_path)?;
        for result in [
            binding.inspect_existing().map(|_| ()),
            binding.open_managed_v6().map(|_| ()),
        ] {
            let error = result.expect_err("old checkout layout must fail closed");
            assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
            assert!(error.to_string().contains("back up"), "{error}");
        }
        assert_eq!(names(&checkout_path)?, before);
        assert!(!checkout_path.join(V6_STORE).try_exists()?);
        assert_eq!(fs::read(&sentinel)?.as_slice(), expected);
    }
    Ok(())
}

#[test]
fn filtered_checkout_entries_fail_closed_without_creating_v6() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let (binding, checkout_path) = empty_checkout(&base, &project)?;
    let staging = checkout_path.join("N0123456.NXA");
    fs::write(&staging, b"abandoned stage")?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        storage_error(binding.open_managed_v6()).kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(fs::read(&staging)?, b"abandoned stage");
    assert!(!checkout_path.join(V6_STORE).try_exists()?);

    let (_fixture, base, project) = checkout_fixture()?;
    let (binding, checkout_path) = empty_checkout(&base, &project)?;
    let other = base.join("other");
    fs::create_dir(&other)?;
    fs::write(other.join("sentinel"), b"redirect target")?;
    make_junction(&checkout_path, "junction", r"..\..\..\other")?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        storage_error(binding.open_managed_v6()).kind(),
        io::ErrorKind::Unsupported
    );
    assert!(!checkout_path.join(V6_STORE).try_exists()?);
    assert!(!other.join(V6_STORE).try_exists()?);
    assert_eq!(fs::read(other.join("sentinel"))?, b"redirect target");
    fs::remove_dir(checkout_path.join("junction"))?;
    Ok(())
}

#[test]
fn non_directory_or_overfull_checkout_layout_fails_closed() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let (binding, checkout_path) = empty_checkout(&base, &project)?;
    fs::write(checkout_path.join(V6_STORE), b"not a directory")?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        storage_error(binding.open_managed_v6()).kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(fs::read(checkout_path.join(V6_STORE))?, b"not a directory");

    let (_fixture, base, project) = checkout_fixture()?;
    let (binding, checkout_path) = empty_checkout(&base, &project)?;
    for name in [V6_STORE, DESKTOP_VIEW, "extra"] {
        let directory = PrivateDirectory::open_or_create(&checkout_path, OsStr::new(name))?;
        drop(directory);
    }
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        storage_error(binding.open_managed_v6()).kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        names(&checkout_path)?,
        vec![
            OsString::from(DESKTOP_VIEW),
            OsString::from("extra"),
            OsString::from(V6_STORE),
        ]
    );
    Ok(())
}

#[test]
fn clean_existing_layout_is_reused_and_desktop_only_initializes_v6() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let (binding, checkout_path) = empty_checkout(&base, &project)?;
    let v6 = PrivateDirectory::open_or_create(&checkout_path, OsStr::new(V6_STORE))?;
    let desktop = PrivateDirectory::open_or_create(&checkout_path, OsStr::new(DESKTOP_VIEW))?;
    v6.try_writer()?
        .create_new(OsStr::new("index"), b"synthetic index")?;
    desktop
        .try_writer()?
        .create_new(OsStr::new("last-view-a"), b"synthetic view")?;
    drop(v6);
    drop(desktop);
    let expected_checkout = BoundRoot::open(&checkout_path)?.identity();
    let expected_v6 = BoundRoot::open(&checkout_path.join(V6_STORE))?.identity();

    let inspected = binding.inspect_existing()?;
    assert_eq!(inspected.checkout_identity()?, expected_checkout);
    assert_eq!(inspected.v6_directory().identity()?, expected_v6);
    drop(inspected);
    let managed = binding.open_managed_v6()?;
    assert_eq!(managed.checkout_identity()?, expected_checkout);
    assert_eq!(managed.v6_directory().identity()?, expected_v6);
    assert_eq!(
        names(&checkout_path)?,
        vec![OsString::from(DESKTOP_VIEW), OsString::from(V6_STORE)]
    );
    assert_eq!(
        managed
            .v6_directory()
            .read(OsStr::new("index"), 64)?
            .as_deref(),
        Some(b"synthetic index".as_slice())
    );
    assert_eq!(
        fs::read(checkout_path.join(DESKTOP_VIEW).join("last-view-a"))?,
        b"synthetic view"
    );
    drop(managed);

    let (_fixture, base, project) = checkout_fixture()?;
    let (binding, checkout_path) = empty_checkout(&base, &project)?;
    let desktop = PrivateDirectory::open_or_create(&checkout_path, OsStr::new(DESKTOP_VIEW))?;
    desktop
        .try_writer()?
        .create_new(OsStr::new("last-view-a"), b"view")?;
    drop(desktop);
    assert!(!checkout_path.join(V6_STORE).try_exists()?);
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::NotFound
    );
    assert!(!checkout_path.join(V6_STORE).try_exists()?);

    let managed = binding.open_managed_v6()?;
    assert_eq!(
        names(&checkout_path)?,
        vec![OsString::from(DESKTOP_VIEW), OsString::from(V6_STORE)]
    );
    assert_eq!(
        fs::read(checkout_path.join(DESKTOP_VIEW).join("last-view-a"))?,
        b"view"
    );
    assert_eq!(
        names(&checkout_path.join(V6_STORE))?,
        Vec::<OsString>::new()
    );
    drop(managed);
    Ok(())
}

#[test]
fn managed_v6_pins_project_and_checkout_after_binding_drops() -> io::Result<()> {
    let (fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    let checkout_path = base
        .join(APP_ROOT)
        .join("sessions")
        .join(&binding.storage_key);
    let managed = binding.open_managed_v6()?;
    drop(binding);
    assert!(fs::rename(&project, fixture.0.join("moved-project")).is_err());
    assert!(fs::rename(&checkout_path, checkout_path.with_file_name("moved")).is_err());
    drop(managed);
    fs::rename(&project, fixture.0.join("moved-project"))?;
    fs::rename(&checkout_path, checkout_path.with_file_name("moved"))?;
    Ok(())
}

#[test]
fn inspection_refuses_redirected_private_hierarchy_without_creating() -> io::Result<()> {
    let (_fixture, base, project) = checkout_fixture()?;
    let binding = AppData::bind_checkout_at(&base, &project)?;
    let app_path = base.join(APP_ROOT);
    let app = PrivateDirectory::open_or_create(&base, OsStr::new(APP_ROOT))?;
    drop(app);
    let other = base.join("other");
    fs::create_dir(&other)?;
    make_junction(&app_path, "sessions", r"..\other")?;
    assert_eq!(
        storage_error(binding.inspect_existing()).kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        storage_error(binding.open_managed_v6()).kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(names(&other)?, Vec::<OsString>::new());
    assert!(!app_path.join(V6_STORE).try_exists()?);
    fs::remove_dir(app_path.join("sessions"))?;
    Ok(())
}

mod coordination;
