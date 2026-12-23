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
fn append(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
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
    assert!(DirectorySessionStore::open(&root.0).is_err());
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
        revision: 0,
    };
    let initial = log::initial(
        &entry,
        &encode_event("checkpoint", checkpoint_value(&cp)).unwrap(),
    )
    .unwrap();
    atomic_write(
        &dir.join("events.new"),
        &initial,
        &mut false,
        sync_directory,
    )
    .unwrap();
    let pending = root.0.join("session-pending.json");
    let row = json!({"session":"pending","generation":1,"logical_revision":0});
    let create = json!({"epoch":0,"before":null,"after":row,"offset":0});
    atomic_write(
        &pending,
        create.to_string().as_bytes(),
        &mut false,
        sync_directory,
    )
    .unwrap();
    assert!(store.list_sessions(1).is_err());
    drop(store);
    assert_eq!(root.open().load_session(id).unwrap(), cp);
    let delete = json!({"epoch":1,"before":row,"after":null,"offset":0});
    atomic_write(
        &pending,
        delete.to_string().as_bytes(),
        &mut false,
        sync_directory,
    )
    .unwrap();
    fs::remove_file(dir.join(EVENTS)).unwrap();
    for _ in 0..2 {
        assert!(root.open().metadata(id).unwrap().is_none());
        assert!(!pending.exists());
    }
}

#[test]
fn legacy_directory_is_not_converted() {
    let root = Root::new();
    let cp = checkpoint("legacy", 0);
    let mut legacy = DirectorySessionStore::open(&root.0).unwrap();
    assert!(legacy.initialize_session(&cp).unwrap());
    drop(legacy);
    let index = root.0.join(index::INDEX);
    let before = fs::read(&index).unwrap();
    assert!(DirectorySessionStore::open_append_only(&root.0).is_err());
    assert_eq!(fs::read(index).unwrap(), before);
    assert_eq!(
        DirectorySessionStore::open(&root.0)
            .unwrap()
            .load_session(cp.session())
            .unwrap(),
        cp
    );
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
fn log_exceeds_snapshot_byte_node_and_count_budgets_and_restores_a_tail() {
    let root = Root::new();
    let mut store = root.open();
    let cp = checkpoint("long", 0);
    let id = cp.session();
    store.save_checkpoint(&cp).unwrap();
    let path = store.directory(id).join(EVENTS);
    let index = fs::read(root.0.join(index::INDEX)).unwrap();
    let batch = vec![user(&"a".repeat(1024)); 256];
    for _ in 0..100 {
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
        let pending = json!({"epoch":1,"before":{"session":"checkpoint","generation":1,"logical_revision":0},
            "after":{"session":"checkpoint","generation":1,"logical_revision":1},"offset":original.len()});
        atomic_write(
            &root.0.join("session-pending.json"),
            pending.to_string().as_bytes(),
            &mut false,
            sync_directory,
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
    store
        .append_source_items(id, &run(), &[user("write")])
        .unwrap();
    assert!(store.record_session_outcome(id, &outcome).is_err());
    store.record_session_intent(id, &intent).unwrap();
    store.record_session_outcome(id, &outcome).unwrap();
    drop(store);
    let before = fs::read(&path).unwrap();
    let mut store = root.open();
    store.record_session_intent(id, &intent).unwrap();
    store.record_session_outcome(id, &outcome).unwrap();
    outcome.truncated = true;
    intent.args = NormalizedArgs::new("{\"path\":\"other\"}").unwrap();
    assert!(store.record_session_intent(id, &intent).is_err());
    assert!(store.record_session_outcome(id, &outcome).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}
