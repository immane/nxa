use super::*;
use nxa_core::store::StoredMessage;
use nxa_core::{
    EffectState, Evidence, ExecutionStatus, ModelContextItem, RunId, SessionCheckpoint,
    SessionStore, ToolOutcomeRecord,
};

fn checkpoint(id: &str, revision: u64, text: &str) -> SessionCheckpoint {
    SessionCheckpoint::new(
        SessionId::new(id).expect("session id"),
        nxa_core::STORE_FORMAT_REVISION,
        revision,
        vec![StoredMessage {
            source: "user".to_owned(),
            text: text.to_owned(),
            complete: true,
        }],
        "synthetic-profile",
    )
    .expect("checkpoint")
}

fn open_store(fixture: &Fixture) -> Result<WindowsManagedStore, Box<dyn std::error::Error>> {
    Ok(WindowsManagedStore::from_fixture(
        fixture.open_v6()?,
        KEY_A,
    )?)
}

#[test]
fn runtime_store_creates_appends_checkpoints_restores_and_deletes() -> TestResult {
    let fixture = Fixture::with_sessions(&[])?;
    let id = SessionId::new("new-session")?;
    let mut store = open_store(&fixture)?;
    let initial = checkpoint(id.as_str(), 1, "first prompt");
    assert!(store.initialize_session(&initial).map_err(|error| {
        eprintln!("initialize_session failed: {:?}", error);
        error
    })?);
    assert!(!store.initialize_session(&initial)?);

    let first = store.list_page(None, 10)?;
    assert_eq!(first.sessions.len(), 1);
    assert_eq!(first.sessions[0].session, id);
    assert_eq!(first.sessions[0].logical_revision, 1);
    assert_eq!(first.projects, vec!["default".to_owned()]);
    assert_eq!(
        store.saved_identity(&id)?,
        Some(("default".to_owned(), 1, 2))
    );

    let run = RunId::new("run-store")?;
    let item = ModelContextItem::user_text("archived prompt")?;
    let record = SourceRecord::new(id.clone(), 1, run.clone(), item)?;
    store.append_source_record(&record)?;
    store.append_source_items(
        &id,
        &run,
        &[ModelContextItem::assistant_text("item-reply", "reply")?],
    )?;
    assert_eq!(store.last_source_sequence(&id)?, 2);
    let loaded = store.load_source_records(&id, 0, 10)?;
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0], record);
    assert_eq!(store.restore_window(&id, 10, 4096)?.map(|r| r.1), Some(0));

    let titled = store.list_page(None, 10)?;
    assert_eq!(
        titled.titles.get(&id).map(String::as_str),
        Some("archived prompt")
    );

    let intent = nxa_core::ToolIntentRecord {
        run: run.clone(),
        call: nxa_core::CallId::new("call-1")?,
        tool: nxa_core::ToolId::new("host_write", 0)?,
        args: nxa_core::NormalizedArgs::new("{}")?,
        scope: nxa_core::ApprovedScope::new("write")?,
    };
    store.record_session_intent(&id, &intent)?;
    store.record_session_intent(&id, &intent)?;
    let outcome = ToolOutcomeRecord {
        run: run.clone(),
        call: nxa_core::CallId::new("call-1")?,
        status: ExecutionStatus::Succeeded,
        effect: EffectState::KnownApplied,
        evidence: Evidence::HostObserved,
        truncated: false,
    };
    store.record_session_outcome(&id, &outcome)?;
    store.record_session_outcome(&id, &outcome)?;

    let next = checkpoint(id.as_str(), 2, "updated view");
    store.save_checkpoint(&next)?;
    assert_eq!(store.load_session(&id)?, next);
    assert_eq!(
        store.saved_identity(&id)?,
        Some(("default".to_owned(), 2, 2))
    );

    // Reopen from disk and verify operation evidence survived.
    drop(store);
    let mut reopened = open_store(&fixture)?;
    assert_eq!(reopened.load_session(&id)?, next);
    let reloaded = reopened.load_source_records(&id, 0, 10)?;
    assert_eq!(reloaded.len(), 2);
    assert_eq!(reloaded[0], record);
    assert_eq!(reopened.last_source_sequence(&id)?, 2);

    reopened.initialize_session(&next)?;
    reopened.delete_session(&id)?;
    assert!(reopened.list_page(None, 10)?.sessions.is_empty());
    assert!(reopened.load_session(&id).is_err());
    drop(reopened);
    let reopened = open_store(&fixture)?;
    assert!(reopened.list_page(None, 10)?.sessions.is_empty());
    Ok(())
}

#[test]
fn maintenance_delete_records_rewrites_preserves_evidence_and_rejects_stale_version() -> TestResult
{
    let fixture = Fixture::new()?;
    let id = golden_id();
    let mut store = open_store(&fixture)?;
    let preview = store.preview_delete(&id, PREVIEW_EDIT, None)?;
    assert_eq!(preview["applied"], json!(false));
    assert_eq!(preview["sequences"], json!(PREVIEW_SEQUENCES));
    let version = preview["version"]
        .as_str()
        .expect("preview version")
        .to_owned();
    let original = fs::read(fixture.events_path(&id))?;
    let applied = store.delete_records(&id, PREVIEW_EDIT, Some(&version))?;
    assert_eq!(applied["applied"], json!(true));
    assert_eq!(applied["sequences"], json!(PREVIEW_SEQUENCES));
    assert_eq!(applied["version"].as_str(), Some(version.as_str()));
    assert_eq!(
        store.saved_identity(&id)?,
        Some(("default".to_owned(), 3, 2))
    );

    let reloaded = store.load_source_records(&id, 0, 10)?;
    assert_eq!(reloaded.len(), 4);
    assert_eq!(
        reloaded
            .iter()
            .map(SourceRecord::sequence)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    let events = fs::read(fixture.events_path(&id))?;
    assert_ne!(events, original);
    let original_text = String::from_utf8_lossy(&original);
    let events_text = String::from_utf8_lossy(&events);
    for line in original_text.lines() {
        if line.contains("\"kind\":\"intent\"") || line.contains("\"kind\":\"outcome\"") {
            assert!(
                events_text.contains(line),
                "operation evidence must be preserved byte for byte"
            );
        }
    }
    let stale = store
        .delete_records(&id, PREVIEW_EDIT, Some(&version))
        .unwrap_err();
    assert_eq!(stale.message(), "stale version; preview again");
    drop(store);
    let reopened = open_store(&fixture)?;
    assert_eq!(reopened.load_source_records(&id, 0, 10)?.len(), 4);
    assert_eq!(
        reopened.saved_identity(&id)?,
        Some(("default".to_owned(), 3, 2))
    );
    Ok(())
}

type TestStoreResult<T> = Result<T, Box<dyn std::error::Error>>;
use super::super::transaction::{self as tx, Pending};

fn open_v6(fixture: &Fixture) -> Result<PrivateDirectory, Box<dyn std::error::Error>> {
    Ok(fixture.open_v6()?)
}

fn session_dir(
    v6: &PrivateDirectory,
    id: &SessionId,
    create: bool,
) -> Result<PrivateDirectory, Box<dyn std::error::Error>> {
    let sessions = v6.open_existing_child(OsStr::new("sessions"))?;
    let name = session_hex(id);
    if create {
        Ok(sessions.open_child(OsStr::new(&name))?)
    } else {
        Ok(sessions.open_existing_child(OsStr::new(&name))?)
    }
}

fn raw_stamp(
    directory: &PrivateDirectory,
    name: &str,
) -> Result<nxa_windows::ntfs::FileStamp, Box<dyn std::error::Error>> {
    let stream = tx::open_file(directory, name)?.ok_or("missing fixture file")?;
    Ok(stream.stamp()?)
}

fn seed_lock(v6: &PrivateDirectory, id: &SessionId) -> Result<(), Box<dyn std::error::Error>> {
    let locks = v6.open_existing_child(OsStr::new("locks"))?;
    publish(&locks, &format!("{}.lock", session_hex(id)), b"")?;
    Ok(())
}

fn entry_for(id: &SessionId, generation: u64, revision: u64, title: Option<&str>) -> Entry {
    Entry {
        id: id.clone(),
        generation,
        revision,
        project: "default".to_owned(),
        title: title.map(str::to_owned),
    }
}

fn reopen_twice(fixture: &Fixture) -> TestStoreResult<WindowsManagedStore> {
    let first = open_store(fixture)?;
    drop(first);
    let second = open_store(fixture)?;
    Ok(second)
}

#[test]
fn crash_recovery_create_resumes_each_publication_state() -> TestStoreResult<()> {
    for state in 0..4 {
        let fixture = Fixture::with_sessions(&[])?;
        let id = SessionId::new("recover-create")?;
        let entry = entry_for(&id, 2, 1, None);
        let cp = checkpoint(id.as_str(), 1, "created after crash");
        let v6 = open_v6(&fixture)?;
        seed_lock(&v6, &id)?;
        let dir = session_dir(&v6, &id, true)?;
        let checkpoint_bytes = log::encode_event("checkpoint", checkpoint_value(&cp))?;
        tx::stage_create_body(&dir, &entry, &checkpoint_bytes)?;
        tx::stage_metadata(&v6, 1, &id, None, Some(&entry))?;
        let pending = Pending {
            epoch: 1,
            offset: 0,
            before: None,
            after: Some(entry.clone()),
        };
        tx::write_pending(&v6, &pending)?;
        match state {
            0 => {}
            1 => tx::move_file(&dir, index::INITIAL, tx::BODY)?,
            2 => {
                tx::move_file(&dir, index::INITIAL, tx::BODY)?;
                tx::move_file(&v6, index::INDEX, tx::INDEX_BACKUP)?;
                tx::move_file(&v6, index::STAGED, index::INDEX)?;
            }
            3 => {
                tx::move_file(&dir, index::INITIAL, tx::BODY)?;
                tx::move_file(&v6, index::INDEX, tx::INDEX_BACKUP)?;
                tx::move_file(&v6, index::STAGED, index::INDEX)?;
                tx::move_file(&v6, index::BINDINGS, tx::PROJECTS_BACKUP)?;
                tx::move_file(&v6, index::PROJECTS_NEW, index::BINDINGS)?;
            }
            _ => unreachable!(),
        }
        drop((dir, v6));
        let mut store = reopen_twice(&fixture)?;
        assert_eq!(
            store.saved_identity(&id)?,
            Some(("default".to_owned(), 1, 2))
        );
        assert_eq!(store.load_session(&id)?, cp);
        assert!(tx::open_file(&fixture.open_v6()?, index::PENDING)?.is_none());
        assert!(!fixture.root.join("v6").join("session-index.old").exists());
        assert!(
            !fixture
                .root
                .join("v6")
                .join("session-projects.old")
                .exists()
        );
        store.delete_session(&id)?;
        assert!(store.list_page(None, 10)?.sessions.is_empty());
    }
    Ok(())
}

#[test]
fn crash_recovery_delete_never_resurrects_deleted_history() -> TestStoreResult<()> {
    for state in 0..3 {
        let fixture = Fixture::with_sessions(&[(GOLDEN, COMPLETE, 2, Some(TITLE))])?;
        let id = golden_id();
        let entry = entry_for(&id, 1, 2, Some(TITLE));
        let v6 = open_v6(&fixture)?;
        let dir = session_dir(&v6, &id, false)?;
        tx::stage_metadata(&v6, 1, &id, Some(&entry), None)?;
        let pending = Pending {
            epoch: 1,
            offset: 0,
            before: Some(entry.clone()),
            after: None,
        };
        tx::write_pending(&v6, &pending)?;
        match state {
            0 => {}
            1 => {
                let stamp = raw_stamp(&dir, tx::BODY)?;
                dir.retire_existing(OsStr::new(tx::BODY), stamp)?;
                dir.sync_namespace()?;
            }
            2 => {
                let stamp = raw_stamp(&dir, tx::BODY)?;
                dir.retire_existing(OsStr::new(tx::BODY), stamp)?;
                dir.sync_namespace()?;
                tx::move_file(&v6, index::INDEX, tx::INDEX_BACKUP)?;
                tx::move_file(&v6, index::STAGED, index::INDEX)?;
            }
            _ => unreachable!(),
        }
        drop((dir, v6));
        let store = reopen_twice(&fixture)?;
        assert!(store.list_page(None, 10)?.sessions.is_empty());
        assert!(store.load_session(&id).is_err());
        assert!(!fixture.events_path(&id).exists());
        assert!(tx::open_file(&fixture.open_v6()?, index::PENDING)?.is_none());
        // Reopening again cannot find or resurrect the deleted session.
        drop(store);
        let store = reopen_twice(&fixture)?;
        assert!(store.list_page(None, 10)?.sessions.is_empty());
        assert!(store.load_session(&id).is_err());
    }
    Ok(())
}

struct TestTree(std::path::PathBuf);

impl TestTree {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nxa-managed-store-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        fs::create_dir(&root).expect("fixture root");
        fs::create_dir(root.join("project")).expect("project");
        Self(root)
    }
}

impl Drop for TestTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn managed_store_initializes_under_injected_known_folder_and_refuses_legacy() -> TestStoreResult<()>
{
    let tree = TestTree::new("managed");
    let base = tree.0.join("local-app-data");
    fs::create_dir(&base)?;
    let project = tree.0.join("project");
    let binding = nxa_windows::app_data::AppData::bind_checkout_at_for_tests(&base, &project)?;
    let checkout = binding
        .open_managed_v6()?
        .coordinate(nxa_windows::app_data::CheckoutMode::Normal)?;
    let mut store =
        WindowsManagedStore::from_coordinated(checkout, super::super::store::Mode::Normal)?;
    let id = SessionId::new("managed-session")?;
    assert!(store.initialize_session(&checkpoint(id.as_str(), 1, "managed"))?);
    assert_eq!(store.list_sessions(10)?.len(), 1);
    let sessions_root = base.join("nxa").join("sessions");
    let checkout_dir = fs::read_dir(&sessions_root)?
        .next()
        .expect("one checkout directory")?
        .path();
    assert!(checkout_dir.join("v6").join("session-index.json").is_file());
    assert!(checkout_dir.join("v6").join("index.lock").is_file());
    assert!(checkout_dir.join("v6").join("locks").is_dir());
    assert!(checkout_dir.join("v6").join("sessions").is_dir());
    drop(store);

    let binding = nxa_windows::app_data::AppData::bind_checkout_at_for_tests(&base, &project)?;
    let inspection = WindowsHistoryInspection::new(
        binding
            .inspect_existing()?
            .coordinate(nxa_windows::app_data::CheckoutMode::Inspect)?,
    );
    assert_eq!(inspection.list_page(None, 10)?.sessions.len(), 1);
    drop(inspection);

    let binding = nxa_windows::app_data::AppData::bind_checkout_at_for_tests(&base, &project)?;
    let maintenance = WindowsManagedStore::from_coordinated(
        binding
            .inspect_existing()?
            .coordinate(nxa_windows::app_data::CheckoutMode::Maintenance)?,
        super::super::store::Mode::Maintenance,
    )?;
    assert_eq!(maintenance.list_sessions(10)?.len(), 1);
    drop(maintenance);

    // A legacy entry beside v6 fails closed without modifying or deleting it.
    let legacy = checkout_dir.join("owner");
    fs::create_dir(&legacy)?;
    let marker = legacy.join("keep");
    fs::write(&marker, b"legacy")?;
    let binding = nxa_windows::app_data::AppData::bind_checkout_at_for_tests(&base, &project)?;
    assert!(binding.open_managed_v6().is_err());
    assert_eq!(fs::read(&marker)?, b"legacy");
    assert!(
        !checkout_dir
            .join("v6")
            .join("session-pending.json")
            .exists()
    );
    Ok(())
}

#[test]
fn crash_recovery_append_rolls_back_torn_tail_and_finishes_committed_metadata()
-> TestStoreResult<()> {
    let fixture = Fixture::with_sessions(&[(GOLDEN, COMPLETE, 2, Some(TITLE))])?;
    let id = golden_id();
    let old = entry_for(&id, 1, 2, Some(TITLE));
    let new = entry_for(&id, 1, 3, Some(TITLE));
    let v6 = open_v6(&fixture)?;
    let dir = session_dir(&v6, &id, false)?;
    let cp = checkpoint(GOLDEN, 3, "checkpoint after crash");
    let bytes = log::encode_event("checkpoint", checkpoint_value(&cp))?;
    tx::stage_metadata(&v6, 1, &id, Some(&old), Some(&new))?;
    let pending = Pending {
        epoch: 1,
        offset: COMPLETE.len() as u64,
        before: Some(old.clone()),
        after: Some(new.clone()),
    };
    tx::write_pending(&v6, &pending)?;
    // Crash before the body append reaches the log: recovery rolls back.
    drop((dir, v6));
    let store = reopen_twice(&fixture)?;
    assert_eq!(
        store.saved_identity(&id)?,
        Some(("default".to_owned(), 2, 1))
    );
    assert_eq!(fs::read(fixture.events_path(&id))?, COMPLETE);
    assert!(tx::open_file(&fixture.open_v6()?, index::PENDING)?.is_none());
    assert!(
        !fixture
            .root
            .join("v6")
            .join("session-index.json.old")
            .exists()
    );
    drop(store);

    // Crash after a torn append and before metadata publication: truncate.
    for state in 0..3 {
        let fixture = Fixture::with_sessions(&[(GOLDEN, COMPLETE, 2, Some(TITLE))])?;
        let v6 = open_v6(&fixture)?;
        let dir = session_dir(&v6, &id, false)?;
        let entry = entry_for(&id, 1, 3, Some(TITLE));
        let old_entry = entry_for(&id, 1, 2, Some(TITLE));
        tx::stage_metadata(&v6, 1, &id, Some(&old_entry), Some(&entry))?;
        let pending = Pending {
            epoch: 1,
            offset: COMPLETE.len() as u64,
            before: Some(old_entry),
            after: Some(entry),
        };
        tx::write_pending(&v6, &pending)?;
        match state {
            0 => {
                let stamp = raw_stamp(&dir, tx::BODY)?;
                let mut update = dir.open_update(OsStr::new(tx::BODY), stamp)?;
                let partial = &bytes[..bytes.len() - 5];
                update.append(COMPLETE.len() as u64, partial)?;
            }
            1 => {
                let stamp = raw_stamp(&dir, tx::BODY)?;
                tx::append_body_bytes(&dir, stamp, COMPLETE.len() as u64, &bytes)?;
            }
            _ => {
                let stamp = raw_stamp(&dir, tx::BODY)?;
                tx::append_body_bytes(&dir, stamp, COMPLETE.len() as u64, &bytes)?;
                tx::move_file(&v6, index::INDEX, tx::INDEX_BACKUP)?;
                tx::move_file(&v6, index::STAGED, index::INDEX)?;
            }
        }
        drop((dir, v6));
        let store = reopen_twice(&fixture)?;
        if state == 0 {
            assert_eq!(
                store.saved_identity(&id)?,
                Some(("default".to_owned(), 2, 1))
            );
            assert_eq!(fs::read(fixture.events_path(&id))?, COMPLETE);
        } else {
            assert_eq!(
                store.saved_identity(&id)?,
                Some(("default".to_owned(), 3, 1))
            );
            assert_eq!(
                fs::read(fixture.events_path(&id))?,
                [COMPLETE, bytes.as_slice()].concat()
            );
        }
        assert!(tx::open_file(&fixture.open_v6()?, index::PENDING)?.is_none());
        assert!(!fixture.root.join("v6").join("session-index.old").exists());
    }
    Ok(())
}

#[test]
fn crash_recovery_rewrite_finishes_moves_and_refuses_unproven_new_body() -> TestStoreResult<()> {
    for state in 0..3 {
        let fixture = Fixture::with_sessions(&[(GOLDEN, COMPLETE, 2, Some(TITLE))])?;
        let id = golden_id();
        let old_entry = entry_for(&id, 1, 2, Some(TITLE));
        let v6 = open_v6(&fixture)?;
        let dir = session_dir(&v6, &id, false)?;
        let stream = tx::open_file(&dir, tx::BODY)?.ok_or("events fixture")?;
        let log = Log::fold(DataFile::new(stream), old_entry.clone())?;
        let mut plan = log::rewrite::Plan::build(&log, PREVIEW_EDIT)?;
        let target = entry_for(&id, 2, plan.revision(), plan.title().as_deref());
        tx::stage_rewrite_body(&dir, &plan, &target)?;
        tx::validate_staged_rewrite(&dir, &plan, &target)?;
        drop(plan);
        drop(log);
        tx::stage_metadata(&v6, 1, &id, Some(&old_entry), Some(&target))?;
        let pending = Pending {
            epoch: 1,
            offset: 0,
            before: Some(old_entry.clone()),
            after: Some(target.clone()),
        };
        tx::write_pending(&v6, &pending)?;
        match state {
            0 => {}
            1 => tx::move_file(&dir, tx::BODY, tx::BODY_BACKUP)?,
            _ => {
                tx::move_file(&dir, tx::BODY, tx::BODY_BACKUP)?;
                tx::move_file(&dir, index::INITIAL, tx::BODY)?;
            }
        }
        drop((dir, v6));
        let store = reopen_twice(&fixture)?;
        assert_eq!(
            store.saved_identity(&id)?,
            Some(("default".to_owned(), 3, 2))
        );
        assert_eq!(store.load_source_records(&id, 0, 10)?.len(), 4);
        let v6 = fixture.open_v6()?;
        assert!(tx::open_file(&v6, index::PENDING)?.is_none());
        assert!(tx::open_file(&v6, index::STAGED)?.is_none());
        assert!(!fixture.root.join("v6").join("session-index.old").exists());
    }

    // A new live generation without the old backup and without durable
    // metadata commit must be refused rather than guessed.
    let fixture = Fixture::with_sessions(&[(GOLDEN, COMPLETE, 2, Some(TITLE))])?;
    let id = golden_id();
    let old_entry = entry_for(&id, 1, 2, Some(TITLE));
    let v6 = open_v6(&fixture)?;
    let dir = session_dir(&v6, &id, false)?;
    let stream = tx::open_file(&dir, tx::BODY)?.ok_or("events fixture")?;
    let log = Log::fold(DataFile::new(stream), old_entry.clone())?;
    let mut plan = log::rewrite::Plan::build(&log, PREVIEW_EDIT)?;
    let target = entry_for(&id, 2, plan.revision(), plan.title().as_deref());
    tx::stage_rewrite_body(&dir, &plan, &target)?;
    drop(plan);
    drop(log);
    tx::stage_metadata(&v6, 1, &id, Some(&old_entry), Some(&target))?;
    let pending = Pending {
        epoch: 1,
        offset: 0,
        before: Some(old_entry),
        after: Some(target),
    };
    tx::write_pending(&v6, &pending)?;
    // Move old away, promote new, then remove the backup without publishing
    // the index: the marker alone cannot prove commit.
    tx::move_file(&dir, tx::BODY, tx::BODY_BACKUP)?;
    tx::move_file(&dir, index::INITIAL, tx::BODY)?;
    let backup = raw_stamp(&dir, tx::BODY_BACKUP)?;
    dir.retire_existing(OsStr::new(tx::BODY_BACKUP), backup)?;
    dir.sync_namespace()?;
    drop((dir, v6));
    assert!(open_store(&fixture).is_err());
    let v6 = fixture.open_v6()?;
    assert!(tx::open_file(&v6, index::PENDING)?.is_some());
    Ok(())
}
