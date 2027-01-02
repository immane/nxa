use super::*;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let n = WRITE_NONCE.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("nxa-append-{}-{n}", std::process::id())))
    }
    fn open(&self) -> AppendOnlySessionStore {
        DirectorySessionStore::open_append_only(&self.0).unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn checkpoint(name: &str, revision: u64) -> SessionCheckpoint {
    SessionCheckpoint::new(
        SessionId::new(name).unwrap(),
        nxa_core::STORE_FORMAT_REVISION,
        revision,
        vec![],
        "test",
    )
    .unwrap()
}
fn user(text: &str) -> ModelContextItem {
    ModelContextItem::user_text(text).unwrap()
}
fn run() -> RunId {
    RunId::new("run-1").unwrap()
}

#[test]
fn branch_reopens_with_only_retained_history_and_never_replaces_an_existing_target() {
    use crate::rewind::{RewindRequest, Settlement, fork_before};
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("source", 7);
    let id = cp.session();
    let branch = SessionId::new("branch").unwrap();
    store.initialize_session(&cp).unwrap();
    store
        .append_source_items(
            id,
            &run(),
            &[
                user("keep"),
                ModelContextItem::assistant_text("answer", "done").unwrap(),
                user("edit"),
            ],
        )
        .unwrap();
    let request = RewindRequest::new(3, 7, 3, Settlement::Idle);
    let draft = fork_before(&mut store, id, &branch, &request).unwrap();
    assert_eq!(draft.text, "edit");
    assert!(fork_before(&mut store, id, &branch, &request).is_err());
    drop(store);
    let store = root.open();
    let restored = crate::recover_session(&store, &branch).unwrap();
    assert_eq!(restored.source_records().len(), 2);
    assert_eq!(restored.source_records()[0].item(), &user("keep"));
    assert_eq!(store.last_source_sequence(id).unwrap(), 3);
}
fn append(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

const UNSUPPORTED_LAYOUT: &str = "unsupported session store layout; back up and reset the store";

fn tree_snapshot(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    fn visit(base: &Path, current: &Path, out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
        let mut entries: Vec<_> = fs::read_dir(current)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let relative = path.strip_prefix(base).unwrap().to_owned();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                out.push((relative, None));
                visit(base, &path, out);
            } else {
                out.push((relative, Some(fs::read(&path).unwrap())));
            }
        }
    }
    let mut out = Vec::new();
    visit(root, root, &mut out);
    out
}

fn assert_all_openers_reject(root: &Path, watched: &Path) {
    let before = tree_snapshot(watched);
    let check = |name: &str, result: Result<AppendOnlySessionStore, AgentError>| {
        let error = match result {
            Ok(_) => panic!("{name} accepted an unsupported store layout"),
            Err(error) => error,
        };
        assert_eq!(error.message(), UNSUPPORTED_LAYOUT, "{name}");
        assert_eq!(tree_snapshot(watched), before, "{name} modified files");
    };
    check("normal", DirectorySessionStore::open_unified(root));
    check("append_only", DirectorySessionStore::open_append_only(root));
    check(
        "inspect",
        DirectorySessionStore::open_unix(root, UnixStoreMode::Inspect),
    );
    check(
        "maintenance",
        DirectorySessionStore::open_unix(root, UnixStoreMode::Maintenance),
    );
    check(
        "inspect_unified",
        DirectorySessionStore::inspect_unified(root),
    );
}

#[test]
fn writers_are_session_scoped_and_paging_survives_more_than_64_sessions() {
    let root = Root::new();
    let mut a = root.open();
    let mut b = root.open();
    let first = checkpoint("A", 0);
    let second = checkpoint("a", 0);
    a.save_checkpoint(&first).unwrap();
    b.save_checkpoint(&second).unwrap();
    assert!(b.prepare_restore(first.session()).is_err());
    assert!(a.delete_session(second.session()).is_err());
    let stale = b.list_page(None, 1).unwrap().next.unwrap();
    a.append_source_items(first.session(), &run(), &[user("saved")])
        .unwrap();
    a.close_session(first.session());
    assert!(!b.initialize_session(&first).unwrap());
    a.prepare_restore(first.session()).unwrap();
    a.finish_restore(first.session(), false);
    b.prepare_restore(first.session()).unwrap();
    b.finish_restore(first.session(), false);
    a.delete_session(first.session()).unwrap();
    assert!(b.list_page(Some(&stale), 1).is_err());
    assert!(b.load_session(first.session()).is_err());
    a.save_checkpoint(&first).unwrap();
    for n in 0..70 {
        let cp = checkpoint(&format!("s-{n}"), 0);
        let writer = if n % 2 == 0 { &mut a } else { &mut b };
        assert!(writer.initialize_session(&cp).unwrap());
        writer.close_session(cp.session());
    }
    let mut seen = HashSet::new();
    let mut cursor = None;
    loop {
        let page = b.list_page(cursor.as_ref(), 7).unwrap();
        for item in page.sessions {
            assert!(seen.insert(item.session));
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 72);
}

#[test]
fn writer_lease_excludes_a_second_process() {
    const CHILD: &str = "NXA_APPEND_TEST_CHILD_ROOT";
    let cp = checkpoint("owned", 0);
    if let Some(directory) = std::env::var_os(CHILD) {
        let mut store = DirectorySessionStore::open_append_only(directory).unwrap();
        assert!(store.prepare_restore(cp.session()).is_err());
        assert!(store.delete_session(cp.session()).is_err());
        store
            .save_checkpoint(&checkpoint("independent", 0))
            .unwrap();
        return;
    }
    let root = Root::new();
    let mut store = root.open();
    store.save_checkpoint(&cp).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "append::tests::writer_lease_excludes_a_second_process",
        ])
        .env(CHILD, &root.0)
        .output()
        .unwrap();
    assert!(child.status.success(), "{child:?}");
    assert_eq!(store.list_sessions(10).unwrap().len(), 2);
}

#[test]
fn interrupted_create_and_delete_finish_from_the_pending_delta() {
    let root = Root::new();
    let store = root.open();
    let cp = checkpoint("pending", 0);
    let id = cp.session();
    let dir = store.directory(id);
    prepare_directory(&dir).unwrap();
    let entry = Entry {
        id: id.clone(),
        generation: 1,
        title: None,
        revision: 0,
        project: "default".into(),
    };
    let initial = log::initial(
        &entry,
        &encode_event("checkpoint", checkpoint_value(&cp)).unwrap(),
    )
    .unwrap();
    host::publish_bytes(&dir.join("events.new"), &initial).unwrap();
    let pending = root.0.join("session-pending.json");
    let row = entry.value();
    let create = json!({"epoch":0,"before":null,"after":row,"offset":0});
    host::publish_bytes(&pending, create.to_string().as_bytes()).unwrap();
    assert!(store.list_sessions(1).is_err());
    drop(store);
    assert_eq!(root.open().load_session(id).unwrap(), cp);
    let delete = json!({"epoch":1,"before":row,"after":null,"offset":0});
    host::publish_bytes(&pending, delete.to_string().as_bytes()).unwrap();
    fs::remove_file(dir.join(EVENTS)).unwrap();
    for _ in 0..2 {
        assert!(root.open().metadata(id).unwrap().is_none());
        assert!(!pending.exists());
    }
}

#[test]
fn unsupported_legacy_layout_is_rejected_without_modification() {
    let base = Root::new();
    prepare_directory(&base.0).unwrap();
    let root = base.0.join("sessions");
    prepare_directory(&root).unwrap();
    let index = root.join(index::INDEX);
    let before = br#"{"revision":1,"sessions":[{"session":"legacy","logical_revision":0}]}"#;
    host::publish_bytes(&index, before).unwrap();
    assert_all_openers_reject(&root, &base.0);
    let body = root.join("session-store.json");
    let snapshot = br#"{"revision":5,"sessions":[]}"#;
    host::publish_bytes(&body, snapshot).unwrap();
    assert_all_openers_reject(&root, &base.0);
    assert_eq!(fs::read(index).unwrap(), before);
    assert_eq!(fs::read(body).unwrap(), snapshot);
    assert!(!root.join(index::BINDINGS).exists());
    assert!(!root.join("session-store.lock").exists());
}

#[test]
fn missing_index_allows_only_empty_initial_bindings() {
    let base = Root::new();
    let root = base.0.join("sessions");
    prepare_directory(&root).unwrap();
    let bindings = root.join(index::BINDINGS);
    host::publish_bytes(&bindings, b"{\n\"saved\":\"default\"\n}\n").unwrap();
    assert_all_openers_reject(&root, &base.0);

    host::publish_bytes(&bindings, b"{\n}\n").unwrap();
    let store = DirectorySessionStore::open_unified(&root).unwrap();
    assert!(store.list_sessions(1).unwrap().is_empty());
}

#[test]
fn mixed_legacy_snapshot_beside_v6_store_is_rejected_without_modification() {
    let base = Root::new();
    prepare_directory(&base.0).unwrap();
    let root = base.0.join("sessions");
    {
        let store = DirectorySessionStore::open_unified(&root).unwrap();
        let mut writer = store.for_project("default").unwrap();
        writer.save_checkpoint(&checkpoint("mixed", 0)).unwrap();
    }
    for name in [
        "session-store.json",
        "session-store.operations.jsonl",
        "tui-session-projects.json",
    ] {
        let legacy = root.join(name);
        host::publish_bytes(&legacy, b"legacy sentinel").unwrap();
        assert_all_openers_reject(&root, &base.0);
        fs::remove_file(legacy).unwrap();
    }
}

#[test]
#[cfg(target_os = "macos")]
fn old_desktop_history_blocks_initializing_a_new_store() {
    let base = Root::new();
    let desktop = base.0.join("desktop/sessions");
    prepare_directory(&desktop).unwrap();
    for name in ["session-store.json", "session-store.operations.jsonl"] {
        let legacy = desktop.join(name);
        host::publish_bytes(&legacy, b"legacy sentinel").unwrap();
        let root = base.0.join("sessions");
        let error = DirectorySessionStore::open_unified(&root).err().unwrap();
        assert_eq!(error.message(), UNSUPPORTED_LAYOUT);
        assert!(!root.exists());
        assert_eq!(fs::read(&legacy).unwrap(), b"legacy sentinel");
        fs::remove_file(legacy).unwrap();
    }
}

#[test]
fn interrupted_migration_marker_blocks_creating_or_opening_the_store() {
    for existing_store in [false, true] {
        let base = Root::new();
        prepare_directory(&base.0).unwrap();
        let root = base.0.join("sessions");
        if existing_store {
            let store = DirectorySessionStore::open_unified(&root).unwrap();
            let mut writer = store.for_project("default").unwrap();
            writer
                .save_checkpoint(&checkpoint("interrupted", 0))
                .unwrap();
        }
        let marker = base.0.join("sessions.migration.json");
        host::publish_bytes(&marker, b"pending").unwrap();
        assert_all_openers_reject(&root, &base.0);
        assert_eq!(fs::read(&marker).unwrap(), b"pending");
        if !existing_store {
            assert!(!root.exists());
        }
    }
}

#[test]
fn project_fork_holds_the_store_guard_until_the_last_drop() {
    let root = Root::new();
    let path = root.0.join("store");
    let server = DirectorySessionStore::open_unified(&path).unwrap();
    let project = server.for_project("project-1").unwrap();
    assert!(!root.0.join("store.migration.lock").exists());
    drop(server);
    let store = existing(&path.join("session-store.lock"), false).unwrap();
    assert!(matches!(
        store.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(project);
    store.try_lock().unwrap();
    assert!(!root.0.join("store.migration.lock").exists());
}

#[test]
fn obsolete_sibling_migration_lock_is_ignored_and_preserved() {
    let root = Root::new();
    prepare_directory(&root.0).unwrap();
    let path = root.0.join("store");
    let sibling = root.0.join("store.migration.lock");
    let sentinel = b"obsolete migration lock\n";
    host::publish_bytes(&sibling, sentinel).unwrap();
    let guard = existing(&sibling, false).unwrap();
    guard.try_lock().unwrap();
    let mut store = DirectorySessionStore::open_unified(&path)
        .unwrap()
        .for_project("default")
        .unwrap();
    store.save_checkpoint(&checkpoint("kept", 0)).unwrap();
    let inspect = DirectorySessionStore::open_unix(&path, UnixStoreMode::Inspect).unwrap();
    assert_eq!(inspect.list_sessions(10).unwrap().len(), 1);
    drop(inspect);
    let maintenance = DirectorySessionStore::open_unix(&path, UnixStoreMode::Maintenance).unwrap();
    assert_eq!(maintenance.list_sessions(10).unwrap().len(), 1);
    drop(maintenance);
    drop(store);
    assert_eq!(fs::read(&sibling).unwrap(), sentinel);
}

#[test]
fn scopes_follow_bindings_across_process_handles_and_reject_foreign_cursors() {
    let root = Root::new();
    let path = root.0.join("store");
    let server = DirectorySessionStore::open_unified(&path).unwrap();
    let mut a = server.for_project("project-1").unwrap();
    let mut b = DirectorySessionStore::open_unified(&path)
        .unwrap()
        .for_project("project-2")
        .unwrap();
    for name in ["a", "b", "c"] {
        a.initialize_session(&checkpoint(name, 0)).unwrap();
    }
    let cursor = a.list_page(None, 1).unwrap().next.unwrap();
    assert!(b.list_page(Some(&cursor), 1).is_err());
    assert!(b.list_sessions(10).unwrap().is_empty());
    let id = SessionId::new("a").unwrap();
    a.close_session(&id);
    assert!(b.prepare_restore(&id).is_err());
    assert!(b.delete_session(&id).is_err());
    assert!(b.initialize_session(&checkpoint("a", 0)).is_err());
    assert_eq!(server.saved_identity(&id).unwrap().unwrap().0, "project-1");
    assert!(server.load_session(&id).is_ok());
    a.delete_session(&id).unwrap();
    b.initialize_session(&checkpoint("a", 0)).unwrap();
    b.close_session(&id);
    assert!(a.load_session(&id).is_err());
    assert_eq!(server.saved_identity(&id).unwrap().unwrap().0, "project-2");
}

#[test]
fn concurrent_publishers_keep_both_updates_and_invalidate_cached_reads() {
    let root = Root::new();
    let reader = root.open();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for name in ["left", "right"] {
            let barrier = &barrier;
            let mut store = root.open();
            scope.spawn(move || {
                barrier.wait();
                for revision in 0..5 {
                    store.save_checkpoint(&checkpoint(name, revision)).unwrap();
                }
            });
        }
    });
    assert_eq!(reader.list_sessions(10).unwrap().len(), 2);
    let cp = checkpoint("left", 4);
    let id = cp.session();
    assert_eq!(reader.load_session(id).unwrap(), cp);
    let mut writer = root.open();
    writer
        .append_source_items(id, &run(), &[user("first")])
        .unwrap();
    writer.close_session(id);
    assert_eq!(reader.last_source_sequence(id).unwrap(), 1);
    writer.delete_session(id).unwrap();
    writer.save_checkpoint(&cp).unwrap();
    writer
        .append_source_items(id, &run(), &[user("other")])
        .unwrap();
    writer.close_session(id);
    assert_eq!(
        reader.load_source_records(id, 0, 1).unwrap()[0].item(),
        &user("other")
    );
}

#[test]
fn private_log_rejects_links_and_external_replacement() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("private", 0);
    let id = cp.session();
    store.save_checkpoint(&cp).unwrap();
    let path = store.directory(id).join(EVENTS);
    let original = path.with_extension("original");
    fs::rename(&path, &original).unwrap();
    std::os::unix::fs::symlink(&original, &path).unwrap();
    assert!(
        store
            .append_source_items(id, &run(), &[user("test")])
            .is_err()
    );
    store.close_session(id);
    assert!(store.prepare_restore(id).is_err());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&original, &path).unwrap();
    assert!(store.prepare_restore(id).is_err());
    fs::remove_file(&original).unwrap();
    assert_eq!(store.last_source_sequence(id).unwrap(), 0);
}

#[test]
fn rewrite_recovery_finishes_before_or_after_the_body_rename() {
    for renamed in [false, true] {
        let root = Root::new();
        let mut store = root.open();
        let cp = checkpoint("pending", 0);
        let id = cp.session();
        store.save_checkpoint(&cp).unwrap();
        store
            .append_source_items(id, &run(), &[user("remove")])
            .unwrap();
        store.close_session(id);
        let dir = store.directory(id);
        let before = store.lookup(id).unwrap().unwrap();
        let after = Entry {
            generation: 3,
            title: None,
            revision: 1,
            ..before.clone()
        };
        let body = log::initial(
            &after,
            &encode_event("checkpoint", checkpoint_value(&checkpoint("pending", 1))).unwrap(),
        )
        .unwrap();
        let stage = dir.join("events.new");
        host::publish_bytes(&stage, &body).unwrap();
        let pending = json!({"epoch":2,"before":before.value(),"after":after.value(),"offset":0});
        host::publish_bytes(
            &root.0.join("session-pending.json"),
            pending.to_string().as_bytes(),
        )
        .unwrap();
        if renamed {
            fs::rename(stage, dir.join(EVENTS)).unwrap()
        }
        drop(store);
        for _ in 0..2 {
            let reopened = root.open();
            assert_eq!(reopened.lookup(id).unwrap(), Some(after.clone()));
            assert_eq!(reopened.last_source_sequence(id).unwrap(), 0);
        }
    }
}

#[test]
fn inspection_is_strictly_read_only_and_missing_locks_fail_without_creation() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let root = Root::new();
    prepare_directory(&root.0).unwrap();
    let store_path = root.0.join("store");
    let id = SessionId::new("inspect").unwrap();
    let lock = store_path
        .join("locks")
        .join(format!("{}.lock", session_hex(&id)));
    let index_lock = store_path.join("index.lock");
    let store_lock = store_path.join("session-store.lock");
    let obsolete_lock = root.0.join("store.migration.lock");
    let private_empty = |path: &Path| {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .unwrap();
    };
    {
        let store = DirectorySessionStore::open_unified(&store_path).unwrap();
        let mut writer = store.for_project("default").unwrap();
        writer.save_checkpoint(&checkpoint("inspect", 0)).unwrap();
        writer
            .append_source_items(&id, &run(), &[user("first")])
            .unwrap();
        assert!(lock.is_file());
        assert!(index_lock.is_file());
        assert!(store_lock.is_file());
        assert!(!obsolete_lock.exists());
        let reader = DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Inspect).unwrap();
        assert!(reader.list_sessions(10).is_ok());
        assert!(reader.load_source_records(&id, 0, 10).is_err());
        assert!(reader.delete_records(&id, &[1], None).is_err());
    }
    let before_index = fs::read(&index_lock).unwrap();
    let before_store = fs::read(&store_lock).unwrap();
    let mut inspection =
        DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Inspect).unwrap();
    let preview = inspection.delete_records(&id, &[1], None).unwrap();
    assert_eq!(preview["applied"], false);
    let version = preview["version"].as_str().unwrap();
    assert!(inspection.delete_records(&id, &[1], Some(version)).is_err());
    assert!(inspection.save_checkpoint(&checkpoint("other", 0)).is_err());
    assert!(inspection.delete_session(&id).is_err());
    assert_eq!(fs::read(&index_lock).unwrap(), before_index);
    assert_eq!(fs::read(&store_lock).unwrap(), before_store);
    assert_eq!(inspection.load_source_records(&id, 0, 10).unwrap().len(), 1);

    let maintenance =
        DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Maintenance).unwrap();
    let maintenance_preview = maintenance.delete_records(&id, &[1], None).unwrap();
    assert_eq!(maintenance_preview["version"], preview["version"]);
    assert_eq!(fs::read(&index_lock).unwrap(), before_index);
    assert_eq!(fs::read(&store_lock).unwrap(), before_store);

    fs::remove_file(&lock).unwrap();
    let missing = DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Inspect).unwrap();
    assert_eq!(missing.list_sessions(10).unwrap().len(), 1);
    assert!(!lock.exists());
    assert!(missing.load_source_records(&id, 0, 10).is_err());
    assert!(missing.delete_records(&id, &[1], None).is_err());
    assert!(!lock.exists());
    let missing_maintenance =
        DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Maintenance).unwrap();
    assert!(missing_maintenance.delete_records(&id, &[1], None).is_err());
    assert!(
        missing_maintenance
            .delete_records(&id, &[1], Some(version))
            .is_err()
    );
    assert!(!lock.exists());

    fs::remove_dir(store_path.join("locks")).unwrap();
    let missing_dir =
        DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Inspect).unwrap();
    assert!(missing_dir.list_sessions(10).is_ok());
    assert!(missing_dir.load_source_records(&id, 0, 10).is_err());
    assert!(missing_dir.delete_records(&id, &[1], None).is_err());
    assert!(!store_path.join("locks").exists());

    for path in [&index_lock, &store_lock] {
        fs::remove_file(path).unwrap();
        assert!(DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Inspect).is_err());
        assert!(DirectorySessionStore::open_unix(&store_path, UnixStoreMode::Maintenance).is_err());
        assert!(!path.exists());
        private_empty(path);
    }
    assert!(!obsolete_lock.exists());
}

#[test]
fn manual_rewrite_preserves_uncertain_operations_and_invalidates_previews() {
    let root = Root::new();
    let mut store = root.open();
    let id = SessionId::new("rewrite").unwrap();
    let cp = SessionCheckpoint::new(
        id.clone(),
        nxa_core::STORE_FORMAT_REVISION,
        2,
        vec![StoredMessage {
            source: "user".into(),
            text: "remove-me".into(),
            complete: true,
        }],
        "profile",
    )
    .unwrap();
    store.save_checkpoint(&cp).unwrap();
    store
        .append_source_items(&id, &run(), &[user("input")])
        .unwrap();
    let intent = ToolIntentRecord {
        run: run(),
        call: CallId::new("write").unwrap(),
        tool: ToolId::new("host_write", nxa_core::M0_REVISION).unwrap(),
        args: NormalizedArgs::new(r#"{"private":"secret"}"#).unwrap(),
        scope: ApprovedScope::new("write").unwrap(),
    };
    let call = nxa_core::ToolCall::new(
        run(),
        nxa_core::TurnId::new("turn").unwrap(),
        intent.call.clone(),
        intent.tool.clone(),
        intent.args.clone(),
    );
    let result = ToolOutcome::new(
        ExecutionStatus::Interrupted,
        EffectState::Unknown,
        Evidence::Uncertain,
        "not confirmed",
        false,
    )
    .unwrap();
    let outcome = ToolOutcomeRecord {
        run: run(),
        call: intent.call.clone(),
        status: result.status(),
        effect: result.effect(),
        evidence: result.evidence(),
        truncated: false,
    };
    store.record_session_intent(&id, &intent).unwrap();
    store.record_session_outcome(&id, &outcome).unwrap();
    store
        .append_source_items(
            &id,
            &run(),
            &[
                ModelContextItem::assistant_call("item", "ref", call).unwrap(),
                ModelContextItem::tool_result(
                    intent.call.clone(),
                    "result",
                    "ref",
                    intent.tool.clone(),
                    result,
                )
                .unwrap(),
                user("remove-me"),
                user("keep"),
            ],
        )
        .unwrap();
    let other = root.open();
    assert!(other.delete_records(&id, &[3], None).is_err());
    store.close_session(&id);
    let path = store.directory(&id).join(EVENTS);
    let before = fs::read(&path).unwrap();
    let records = other.records(&id, 0, 20).unwrap();
    assert!(!records.to_string().contains("secret"));
    assert!(other.delete_records(&id, &[1], None).is_err());
    assert!(other.delete_records(&id, &[6], None).is_err());
    let preview = other.delete_records(&id, &[3, 4], None).unwrap();
    assert_eq!(preview["sequences"], json!([2, 3, 4]));
    assert_eq!(fs::read(&path).unwrap(), before);
    store
        .append_source_items(&id, &run(), &[user("late")])
        .unwrap();
    store.close_session(&id);
    assert!(
        other
            .delete_records(&id, &[3, 4], preview["version"].as_str())
            .is_err()
    );
    let preview = other.delete_records(&id, &[3, 4], None).unwrap();
    let token = preview["version"].as_str().unwrap();
    other.delete_records(&id, &[3, 4], Some(token)).unwrap();
    assert!(other.delete_records(&id, &[2], Some(token)).is_err());
    assert_eq!(other.last_source_sequence(&id).unwrap(), 3);
    assert!(!fs::read_to_string(&path).unwrap().contains("remove-me"));
    let mut reopened = root.open();
    let cp = reopened.load_session(&id).unwrap();
    assert_eq!(cp.logical_revision(), 3);
    assert_eq!(cp.profile(), "profile");
    assert_eq!(
        reopened.load_source_records(&id, 1, 1).unwrap()[0].item(),
        &user("keep")
    );
    let after = fs::read(&path).unwrap();
    reopened.record_session_intent(&id, &intent).unwrap();
    reopened.record_session_outcome(&id, &outcome).unwrap();
    assert_eq!(fs::read(&path).unwrap(), after);
}

#[test]
fn operation_counts_can_exceed_both_legacy_limits() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("operations", 0);
    let id = cp.session();
    store.initialize_session(&cp).unwrap();
    store
        .append_source_items(id, &run(), &[user("start")])
        .unwrap();
    let path = store.directory(id).join(EVENTS);
    drop(store);
    // Seed a valid prefix without thousands of synchronous writes in CI.
    let mut buf = Vec::new();
    for n in 0..nxa_core::store::MAX_INTENT_RECORDS {
        let call = format!("call-{n}");
        buf.extend(
            encode_event(
                "intent",
                json!({"run":"run-1","call":call,
            "tool":"read","tool_revision":nxa_core::M0_REVISION,"args":"{}","scope":"read"}),
            )
            .unwrap(),
        );
        let outcome = ToolOutcomeRecord {
            run: run(),
            call: CallId::new(call).unwrap(),
            status: ExecutionStatus::Succeeded,
            effect: EffectState::Unknown,
            evidence: Evidence::Uncertain,
            truncated: false,
        };
        buf.extend(encode_event("outcome", outcome_value(&outcome)).unwrap());
    }
    append(&path, &buf);
    let mut store = root.open();
    let intent = ToolIntentRecord {
        run: run(),
        call: CallId::new("extra").unwrap(),
        tool: ToolId::new("read", nxa_core::M0_REVISION).unwrap(),
        args: NormalizedArgs::new("{}").unwrap(),
        scope: ApprovedScope::new("read").unwrap(),
    };
    store.record_session_intent(id, &intent).unwrap();
    let outcome = ToolOutcomeRecord {
        run: run(),
        call: intent.call,
        status: ExecutionStatus::Succeeded,
        effect: EffectState::Unknown,
        evidence: Evidence::Uncertain,
        truncated: false,
    };
    store.record_session_outcome(id, &outcome).unwrap();
    drop(store);
    assert_eq!(root.open().load_session(id).unwrap(), cp);
}

#[test]
fn old_or_incomplete_exchanges_do_not_leak_into_restore() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("window", 0);
    let id = cp.session();
    store.initialize_session(&cp).unwrap();
    let items = [
        user("first"),
        ModelContextItem::assistant_text("a", "old").unwrap(),
        user("second"),
        ModelContextItem::assistant_text("b", "new").unwrap(),
    ];
    store.append_source_items(id, &run(), &items).unwrap();
    let (tail, omitted) = store.restore_window(id, 3, 4096).unwrap().unwrap();
    assert_eq!(omitted, 2);
    assert_eq!(tail[0].item(), &items[2]);
    assert!(store.restore_window(id, 1, 4096).is_err());
    let path = store.directory(id).join(EVENTS);
    let before = fs::metadata(&path).unwrap().len();
    assert!(
        store
            .append_source_items(id, &run(), &vec![user(&"x".repeat(32768)); 512])
            .is_err()
    );
    assert_eq!(fs::metadata(&path).unwrap().len(), before);
    assert_eq!(store.last_source_sequence(id).unwrap(), 4);
}

#[test]
#[ignore = "manual store measurement; run one process per NXA_BENCH_BATCHES value"]
fn measure_history_reads() {
    use std::time::Instant;
    // The complete CI suite runs ignored tests. Ten reverse pages need 1,000 records.
    let batches = match std::env::var("NXA_BENCH_BATCHES") {
        Err(std::env::VarError::NotPresent) => 4,
        value => value.unwrap().parse::<usize>().unwrap(),
    };
    assert!(batches >= 4, "NXA_BENCH_BATCHES must be at least 4");
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("bench", 0);
    let id = cp.session();
    store.save_checkpoint(&cp).unwrap();
    let items = vec![user(&"x".repeat(1024)); 256];
    for _ in 0..batches {
        store.append_source_items(id, &run(), &items).unwrap();
    }
    let bytes = fs::metadata(store.directory(id).join(EVENTS))
        .unwrap()
        .len();
    drop(store);
    let store = root.open();
    let start = Instant::now();
    assert_eq!(store.list_sessions(10).unwrap().len(), 1);
    let list = start.elapsed();
    let start = Instant::now();
    let last = store.last_source_sequence(id).unwrap();
    let cold = start.elapsed();
    assert_eq!(last, batches as u64 * 256);
    let start = Instant::now();
    for _ in 0..10 {
        assert_eq!(
            store
                .restore_window(id, 64, 65536)
                .unwrap()
                .unwrap()
                .0
                .len(),
            64
        );
    }
    let warm = start.elapsed() / 10;
    let start = Instant::now();
    for i in 1..=10 {
        let page = store.load_source_records(id, last - i * 100, 100).unwrap();
        assert_eq!(page.last().unwrap().sequence(), last - (i - 1) * 100);
    }
    let reverse = start.elapsed() / 10;
    println!("bytes={bytes} list={list:?} cold={cold:?} warm={warm:?} reverse={reverse:?}");
}

#[test]
fn log_exceeds_snapshot_byte_node_and_count_budgets_and_restores_a_tail() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("long", 0);
    let id = cp.session();
    store.save_checkpoint(&cp).unwrap();
    let path = store.directory(id).join(EVENTS);
    let batch = vec![user(&"a".repeat(1024)); 256];
    store.append_source_items(id, &run(), &batch).unwrap();
    assert_eq!(
        store.list_page(None, 1).unwrap().titles[id],
        format!("{}…", "a".repeat(80))
    );
    let index = fs::read(root.0.join(index::INDEX)).unwrap();
    for _ in 1..100 {
        store.append_source_items(id, &run(), &batch).unwrap();
    }
    assert!(fs::metadata(&path).unwrap().len() > MAX_STORE_BYTES as u64);
    assert_eq!(fs::read(root.0.join(index::INDEX)).unwrap(), index);
    drop(store);
    let mut store = root.open();
    store.prepare_restore(id).unwrap();
    assert_eq!(store.last_source_sequence(id).unwrap(), 25600);
    assert!(store.writers[id].log.spans_count() > 1);
    let page = store.load_source_records(id, 25299, 100).unwrap();
    assert_eq!(page.first().unwrap().sequence(), 25300);
    assert_eq!(page.last().unwrap().sequence(), 25399);
    let (suffix, omitted) = store.restore_window(id, 20, 3072).unwrap().unwrap();
    assert_eq!((suffix.len(), omitted), (3, 25597));
    assert_eq!(
        store
            .append_source_items(id, &run(), &[user("continue")])
            .unwrap(),
        25601
    );
}

#[test]
fn complete_conflicts_are_not_repaired_and_a_torn_batch_is_never_visible() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("history", 0);
    let id = cp.session();
    store.save_checkpoint(&cp).unwrap();
    let path = store.directory(id).join(EVENTS);
    let before = fs::read(&path).unwrap();
    store.writers.get_mut(id).unwrap().log.threshold = before.len() as u64 + 1;
    store
        .append_source_items(id, &run(), &[user("a"), user("b")])
        .unwrap();
    assert!(store.take_size_warning(id));
    assert!(!store.take_size_warning(id));
    let src = store.load_source_records(id, 0, 1).unwrap().remove(0);
    let good = fs::read(&path).unwrap();
    store.append_source_record(&src).unwrap();
    for seq in [1, 4] {
        let bad = SourceRecord::new(id.clone(), seq, run(), user("different")).unwrap();
        assert!(store.append_source_record(&bad).is_err());
    }
    assert_eq!(fs::read(&path).unwrap(), good);
    drop(store);
    append(&path, &good[before.len()..good.len() - 1]);
    let mut reopened = root.open();
    assert_eq!(reopened.last_source_sequence(id).unwrap(), 2);
    assert!(fs::metadata(&path).unwrap().len() > good.len() as u64);
    reopened.prepare_restore(id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), good);
    drop(reopened);
    append(
        &path,
        b"{\"kind\":\"intent\",\"kind\":\"outcome\",\"record\":{}}\npartial",
    );
    let bad = fs::read(&path).unwrap();
    let mut reopened = root.open();
    assert!(reopened.prepare_restore(id).is_err());
    assert_eq!(fs::read(&path).unwrap(), bad);
    assert_eq!(reopened.list_sessions(1).unwrap().len(), 1);
}

#[test]
fn first_prompt_and_index_title_recover_together() {
    for complete in [false, true] {
        let root = Root::new();
        let mut store = root.open();
        let cp = checkpoint("first", 0);
        let id = cp.session();
        store.save_checkpoint(&cp).unwrap();
        let path = store.directory(id).join(EVENTS);
        let before = store.lookup(id).unwrap().unwrap();
        let after = Entry {
            title: Some("first prompt".into()),
            ..before.clone()
        };
        let pending = json!({"epoch":1,"before":before.value(),"after":after.value(),"offset":fs::metadata(&path).unwrap().len()});
        host::publish_bytes(
            &root.0.join("session-pending.json"),
            pending.to_string().as_bytes(),
        )
        .unwrap();
        let mut bytes = store
            .writer(id)
            .unwrap()
            .encode_items(&run(), &[user("first\nprompt")])
            .unwrap();
        if !complete {
            bytes.pop();
        }
        append(&path, &bytes);
        drop(store);
        let mut store = root.open();
        assert_eq!(store.last_source_sequence(id).unwrap(), u64::from(complete));
        assert_eq!(
            store.list_page(None, 1).unwrap().titles.contains_key(id),
            complete
        );
        let record = SourceRecord::new(id.clone(), 1, run(), user("first\nprompt")).unwrap();
        store.append_source_record(&record).unwrap();
        drop(store);
        fs::remove_file(path).unwrap();
        assert_eq!(
            root.open().list_page(None, 1).unwrap().titles[id],
            "first prompt"
        );
    }
}

#[test]
fn published_checkpoint_with_a_torn_tail_preserves_recovery_evidence() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("torn", 0);
    let id = cp.session();
    store.save_checkpoint(&cp).unwrap();
    let before = store.lookup(id).unwrap().unwrap();
    let path = store.directory(id).join(EVENTS);
    let offset = fs::metadata(&path).unwrap().len();
    store.save_checkpoint(&checkpoint("torn", 1)).unwrap();
    let after = store.lookup(id).unwrap().unwrap();
    drop(store);
    let mut torn = fs::read(&path).unwrap();
    assert_eq!(torn.pop(), Some(b'\n'));
    fs::write(&path, &torn).unwrap();
    let marker = root.0.join("session-pending.json");
    let pending = json!({
        "epoch": 1, "before": before.value(), "after": after.value(), "offset": offset
    })
    .to_string();
    host::publish_bytes(&marker, pending.as_bytes()).unwrap();
    for _ in 0..2 {
        assert!(DirectorySessionStore::open_append_only(&root.0).is_err());
        assert_eq!(fs::read(&path).unwrap(), torn);
        assert_eq!(fs::read_to_string(&marker).unwrap(), pending);
    }
}

#[test]
fn published_create_validates_all_staged_bindings_and_body_before_replacement() {
    for fault in ["later-row", "missing-body", "none"] {
        let root = Root::new();
        let mut store = root.open();
        let live = root.0.join(index::BINDINGS);
        store.save_checkpoint(&checkpoint("z", 0)).unwrap();
        let original = fs::read(&live).unwrap();
        let cp = checkpoint("a", 0);
        let id = cp.session();
        store.save_checkpoint(&cp).unwrap();
        let dir = store.directory(id);
        let after = store.lookup(id).unwrap().unwrap();
        drop(store);
        let staged = dir.join("projects.new");
        fs::rename(&live, &staged).unwrap();
        host::publish_bytes(&live, &original).unwrap();
        if fault == "later-row" {
            append(&staged, b"unexpected\n");
        } else if fault == "missing-body" {
            fs::remove_file(dir.join(EVENTS)).unwrap();
        }
        let candidate = fs::read(&staged).unwrap();
        let marker = root.0.join("session-pending.json");
        let pending = json!({"epoch":1,"before":null,"after":after.value(),"offset":0}).to_string();
        host::publish_bytes(&marker, pending.as_bytes()).unwrap();
        for _ in 0..2 {
            if fault == "none" {
                let reopened = root.open();
                assert_eq!(reopened.load_session(id).unwrap(), cp);
                assert_eq!(reopened.list_sessions(10).unwrap().len(), 2);
                assert_eq!(fs::read(&live).unwrap(), candidate);
                assert!(!staged.exists() && !marker.exists());
            } else {
                assert!(DirectorySessionStore::open_append_only(&root.0).is_err());
                assert_eq!(fs::read(&live).unwrap(), original);
                assert_eq!(fs::read(&staged).unwrap(), candidate);
                assert_eq!(fs::read_to_string(&marker).unwrap(), pending);
            }
        }
    }
}

#[test]
fn checkpoint_publication_recovers_at_either_side_of_the_log_sync() {
    for complete in [false, true] {
        let root = Root::new();
        let mut store = root.open();
        let cp = checkpoint("checkpoint", 0);
        let next = checkpoint("checkpoint", 1);
        let id = cp.session();
        store.save_checkpoint(&cp).unwrap();
        let path = store.directory(id).join(EVENTS);
        let original = fs::read(&path).unwrap();
        let before = store.lookup(id).unwrap().unwrap();
        let after = Entry {
            revision: 1,
            ..before.clone()
        };
        let pending = json!({"epoch":1,"before":before.value(),"after":after.value(),"offset":original.len()});
        host::publish_bytes(
            &root.0.join("session-pending.json"),
            pending.to_string().as_bytes(),
        )
        .unwrap();
        let mut bytes = encode_event("checkpoint", checkpoint_value(&next)).unwrap();
        if !complete {
            bytes.pop();
        }
        append(&path, &bytes);
        drop(store);
        for _ in 0..2 {
            let store = root.open();
            assert_eq!(
                store.load_session(id).unwrap().logical_revision(),
                u64::from(complete)
            );
            assert_eq!(
                store.metadata(id).unwrap().unwrap().logical_revision,
                u64::from(complete)
            );
        }
        let mut store = root.open();
        store.save_checkpoint(&next).unwrap();
        let published = fs::read(&path).unwrap();
        assert!(published.starts_with(&original));
        store.save_checkpoint(&next).unwrap();
        assert!(store.save_checkpoint(&cp).is_err());
        assert_eq!(fs::read(path).unwrap(), published);
    }
}

#[test]
fn operation_evidence_is_owned_and_retries_compare_full_content_after_reopen() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("tools", 0);
    let id = cp.session();
    store.save_checkpoint(&cp).unwrap();
    let path = store.directory(id).join(EVENTS);
    let mut intent = ToolIntentRecord {
        run: run(),
        call: CallId::new("call-1").unwrap(),
        tool: ToolId::new("host_write", nxa_core::M0_REVISION).unwrap(),
        args: NormalizedArgs::new("{}").unwrap(),
        scope: ApprovedScope::new("write").unwrap(),
    };
    let mut outcome = ToolOutcomeRecord {
        run: run(),
        call: intent.call.clone(),
        status: ExecutionStatus::Interrupted,
        effect: EffectState::Unknown,
        evidence: Evidence::Uncertain,
        truncated: false,
    };
    assert!(store.record_session_intent(id, &intent).is_err());
    let denied = ToolOutcomeRecord {
        call: CallId::new("refused").unwrap(),
        status: ExecutionStatus::Denied,
        effect: EffectState::NotStarted,
        evidence: Evidence::HostObserved,
        ..outcome.clone()
    };
    assert!(store.record_session_outcome(id, &denied).is_err());
    store
        .append_source_items(id, &run(), &[user("write")])
        .unwrap();
    store.record_session_outcome(id, &denied).unwrap();
    assert!(store.record_session_outcome(id, &outcome).is_err());
    store.record_session_intent(id, &intent).unwrap();
    store.record_session_outcome(id, &outcome).unwrap();
    drop(store);
    let before = fs::read(&path).unwrap();
    let mut store = root.open();
    store.record_session_outcome(id, &denied).unwrap();
    let refused = ToolIntentRecord {
        call: denied.call,
        ..intent.clone()
    };
    assert!(store.record_session_intent(id, &refused).is_err());
    store.record_session_intent(id, &intent).unwrap();
    store.record_session_outcome(id, &outcome).unwrap();
    outcome.truncated = true;
    intent.args = NormalizedArgs::new("{\"path\":\"other\"}").unwrap();
    assert!(store.record_session_intent(id, &intent).is_err());
    assert!(store.record_session_outcome(id, &outcome).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}
