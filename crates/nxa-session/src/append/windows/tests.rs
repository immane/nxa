#[path = "tests/append.rs"]
mod append;
#[path = "tests/cache.rs"]
mod cache;
#[path = "tests/child.rs"]
mod child;
#[path = "tests/interruption.rs"]
mod interruption;
#[path = "tests/limits.rs"]
mod limits;
#[path = "tests/measure.rs"]
mod measure;
#[path = "tests/metadata.rs"]
mod metadata;
#[path = "tests/process.rs"]
mod process;
#[path = "tests/rewrite.rs"]
mod rewrite;
#[path = "tests/store.rs"]
mod store;

use super::*;
use crate::session_hex;
use nxa_core::store::SessionCursor;
use nxa_core::{AgentError, ErrorCategory, SessionId};
use nxa_windows::ntfs::PrivateDirectory;
use serde_json::json;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const COMPLETE: &[u8] = include_bytes!("../fixtures/complete.jsonl");
const MALFORMED_COMPLETE_LINE: &[u8] = include_bytes!("../fixtures/malformed_complete_line.jsonl");
const TORN_TAIL: &[u8] = include_bytes!("../fixtures/torn_tail.jsonl");

const KEY_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const KEY_B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const GOLDEN: &str = "golden-session";
const CORRUPT: &str = "z-corrupt";
const TITLE: &str = "Synthetic golden prompt";
const PREVIEW_EDIT: &[u64] = &[5];
const PREVIEW_SEQUENCES: [u64; 2] = [5, 6];
const NEXT_BATCH: &[u8] = br#"{"kind":"source_batch","record":[{"session":"golden-session","sequence":7,"run":"run-golden","item":{"kind":"user_text","text":"Third synthetic prompt"}}]}
"#;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type SessionSpec<'a> = (&'a str, &'a [u8], u64, Option<&'a str>);

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> io::Result<Self> {
        Self::with_sessions(&[
            (GOLDEN, COMPLETE, 2, Some(TITLE)),
            (CORRUPT, MALFORMED_COMPLETE_LINE, 2, Some(TITLE)),
        ])
    }

    fn corrupt_only() -> io::Result<Self> {
        Self::with_sessions(&[(GOLDEN, MALFORMED_COMPLETE_LINE, 2, Some(TITLE))])
    }

    fn torn_tail() -> io::Result<Self> {
        Self::with_sessions(&[(GOLDEN, TORN_TAIL, 2, Some(TITLE))])
    }

    fn non_default_project() -> io::Result<Self> {
        Self::with_project_binding(&[(GOLDEN, COMPLETE, 2, Some(TITLE))], "project-1")
    }

    fn with_sessions(sessions: &[SessionSpec<'_>]) -> io::Result<Self> {
        Self::with_project_binding(sessions, "default")
    }

    fn with_project_binding(sessions: &[SessionSpec<'_>], project: &str) -> io::Result<Self> {
        let root = unique_root()?;
        let built = (|| -> io::Result<()> {
            let v6 = PrivateDirectory::open_or_create(&root, OsStr::new("v6"))?;
            let locks = v6.open_child(OsStr::new("locks"))?;
            let bodies = v6.open_child(OsStr::new("sessions"))?;
            publish(&v6, "session-index.json", &index_bytes(1, sessions))?;
            publish(
                &v6,
                "session-projects.json",
                &bindings_bytes(sessions, project),
            )?;
            publish(&v6, "index.lock", b"")?;
            for &(name, log, _, _) in sessions {
                let id = SessionId::new(name).expect("fixture session ID");
                let hex = session_hex(&id);
                publish(&locks, &format!("{hex}.lock"), b"")?;
                let directory = bodies.open_child(OsStr::new(&hex))?;
                publish(&directory, "events.jsonl", log)?;
            }
            Ok(())
        })();
        if let Err(error) = built {
            let _ = fs::remove_dir_all(&root);
            return Err(error);
        }
        Ok(Self { root })
    }

    fn open_v6(&self) -> io::Result<PrivateDirectory> {
        PrivateDirectory::open_existing(&self.root, OsStr::new("v6"))
    }

    fn inspect(&self, key: &str) -> WindowsHistoryInspection {
        inspect_fixture(self.open_v6().expect("reopen fixture v6"), key)
    }

    fn lock_path(&self, id: &SessionId) -> PathBuf {
        self.root
            .join("v6")
            .join("locks")
            .join(format!("{}.lock", session_hex(id)))
    }

    fn events_path(&self, id: &SessionId) -> PathBuf {
        self.root
            .join("v6")
            .join("sessions")
            .join(session_hex(id))
            .join("events.jsonl")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.root) {
            eprintln!("Windows history fixture cleanup failed: {error}");
        }
    }
}

fn golden_id() -> SessionId {
    SessionId::new(GOLDEN).expect("golden session ID")
}

fn unique_root() -> io::Result<PathBuf> {
    for _ in 0..32 {
        let path = std::env::temp_dir().join(format!(
            "nxa-windows-history-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn publish(directory: &PrivateDirectory, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut stage = directory.stage_new()?;
    stage.write_all(bytes)?;
    stage.publish_new(OsStr::new(name))?;
    Ok(())
}

fn index_bytes(epoch: u64, sessions: &[SessionSpec<'_>]) -> Vec<u8> {
    let mut bytes = format!("[{{\"revision\":6,\"epoch\":{epoch}}}\n").into_bytes();
    for &(name, _, revision, title) in sessions {
        bytes.push(b',');
        let row = json!({
            "session": name,
            "generation": 1,
            "logical_revision": revision,
            "title": title,
        });
        bytes.extend_from_slice(row.to_string().as_bytes());
        bytes.push(b'\n');
    }
    bytes.extend_from_slice(b"]\n");
    bytes
}

fn bindings_bytes(sessions: &[SessionSpec<'_>], project: &str) -> Vec<u8> {
    let mut bytes = b"{\n".to_vec();
    for (index, &(name, _, _, _)) in sessions.iter().enumerate() {
        if index > 0 {
            bytes.push(b',');
        }
        bytes.extend_from_slice(format!("\"{name}\":\"{project}\"\n").as_bytes());
    }
    bytes.extend_from_slice(b"}\n");
    bytes
}

// Complete relative tree contents including empty directories and empty files.
fn tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    fn walk(root: &Path, directory: &Path, out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
        let mut entries: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                out.push((relative, None));
                walk(root, &path, out);
            } else {
                out.push((relative, Some(fs::read(&path).unwrap())));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

fn assert_key_format(key: &str) {
    assert_eq!(key.len(), 64);
    assert!(
        key.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "checkout key must be 64 lowercase hex characters"
    );
}

fn assert_no_keys(text: &str) {
    for key in [KEY_A, KEY_B] {
        assert!(!text.contains(key), "raw checkout key leaked into a string");
    }
}

fn storage_error(result: Result<impl std::fmt::Debug, AgentError>) -> AgentError {
    let error = result.expect_err("expected a read-only store refusal");
    assert_eq!(error.category(), ErrorCategory::StorageFailure);
    assert_no_keys(&error.to_string());
    error
}

fn assert_storage_error(result: Result<impl std::fmt::Debug, AgentError>, message: &str) {
    assert_eq!(storage_error(result).message(), message);
}

#[test]
fn restore_window_reuses_pages_and_only_returns_complete_exchanges() -> TestResult {
    let fixture = Fixture::new()?;
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    let id = golden_id();
    inspection.records(&id, 0, 2)?;
    let (suffix, omitted) = inspection.restore_window(&id, 3, 4096)?;
    assert_eq!(inspection.cache_hits(), 1);
    assert_eq!(omitted, 4);
    assert_eq!(suffix.len(), 2);
    assert_eq!((suffix[0].sequence(), suffix[1].sequence()), (5, 6));
    let bytes = suffix
        .iter()
        .map(|r| r.item().payload_bytes())
        .sum::<usize>();
    assert_eq!(inspection.restore_window(&id, 2, bytes)?, (suffix, 4));
    for (items, budget) in [(1, 4096), (6, bytes - 1)] {
        let error = inspection.restore_window(&id, items, budget).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::ResourceLimit);
    }
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn checkouts_isolate_cursors_versions_and_records_without_leaking_keys() -> TestResult {
    assert_key_format(KEY_A);
    assert_key_format(KEY_B);
    assert_ne!(KEY_A, KEY_B);

    let fixture_a = Fixture::new()?;
    let fixture_b = Fixture::new()?;
    let before_a = tree(&fixture_a.root);
    let before_b = tree(&fixture_b.root);
    let inspection_a = fixture_a.inspect(KEY_A);
    let inspection_b = fixture_b.inspect(KEY_B);
    let golden = golden_id();

    // Both checkouts expose the same epoch, index IDs, projects and titles.
    let all_a = inspection_a.list_page(None, 10)?;
    let all_b = inspection_b.list_page(None, 10)?;
    assert_eq!(all_a.sessions, all_b.sessions);
    assert_eq!(all_a.projects, all_b.projects);
    assert_eq!(all_a.titles, all_b.titles);
    let listed: Vec<_> = all_a
        .sessions
        .iter()
        .map(|entry| (entry.session.as_str(), entry.logical_revision))
        .collect();
    assert_eq!(listed, vec![(GOLDEN, 2), (CORRUPT, 2)]);
    assert_eq!(
        all_a.projects,
        vec!["default".to_owned(), "default".to_owned()]
    );
    assert_eq!(all_a.titles.get(&golden).map(String::as_str), Some(TITLE));
    assert!(all_a.next.is_none());

    // Cursors encode and decode across checkouts only within their own scope.
    let first_a = inspection_a.list_page(None, 1)?;
    let first_b = inspection_b.list_page(None, 1)?;
    assert_eq!(first_a.sessions.len(), 1);
    assert_eq!(first_a.sessions[0].session.as_str(), GOLDEN);
    let cursor_a = first_a.next.expect("first page has a continuation");
    let cursor_b = first_b.next.expect("first page has a continuation");
    let token_a = cursor_a.encode();
    let token_b = cursor_b.encode();
    assert_ne!(token_a, token_b);
    assert_eq!(token_a, cursor_a.encode());
    assert_no_keys(&token_a);
    assert_no_keys(&token_b);
    let decoded_a = SessionCursor::decode(&token_a).expect("cursor decodes");
    assert_eq!(decoded_a.encode(), token_a);
    let rest_a = inspection_a.list_page(Some(&decoded_a), 10)?;
    assert_eq!(rest_a.sessions.len(), 1);
    assert_eq!(rest_a.sessions[0].session.as_str(), CORRUPT);
    assert!(rest_a.next.is_none());
    let decoded_b = SessionCursor::decode(&token_b).expect("cursor decodes");
    assert_eq!(
        inspection_b.list_page(Some(&decoded_b), 10)?.sessions.len(),
        1
    );
    let cursor_refusal = "session listing changed; refresh the cursor";
    assert_storage_error(inspection_b.list_page(Some(&decoded_a), 10), cursor_refusal);
    assert_storage_error(inspection_a.list_page(Some(&decoded_b), 10), cursor_refusal);

    // Records paginate and version tokens are checkout-scoped.
    let records_a = inspection_a.records(&golden, 0, 10)?;
    assert_no_keys(&records_a.to_string());
    assert_eq!(
        records_a["records"]
            .as_array()
            .expect("records array")
            .len(),
        6
    );
    assert!(records_a["next_after"].is_null());
    let version_a = records_a["version"]
        .as_str()
        .expect("records version")
        .to_owned();
    assert_no_keys(&version_a);
    let page = inspection_a.records(&golden, 0, 3)?;
    assert_eq!(page["next_after"], json!(3));
    assert_eq!(page["records"].as_array().expect("records page").len(), 3);
    let page = inspection_a.records(&golden, 3, 3)?;
    assert!(page["next_after"].is_null());
    assert_eq!(page["records"][0]["sequence"], json!(4));
    let page = inspection_a.records(&golden, 6, 3)?;
    assert_eq!(page["records"].as_array().expect("empty page").len(), 0);
    assert!(page["next_after"].is_null());

    // Preview and version checks refuse writes and mismatch without modifying files.
    let preview_a = inspection_a.preview_delete(&golden, PREVIEW_EDIT, None)?;
    assert_no_keys(&preview_a.to_string());
    assert_eq!(preview_a["applied"], json!(false));
    assert_eq!(preview_a["sequences"], json!(PREVIEW_SEQUENCES));
    assert_eq!(preview_a["original_bytes"], json!(COMPLETE.len() as u64));
    let temporary = preview_a["temporary_bytes"]
        .as_u64()
        .expect("temporary bytes");
    assert!(temporary > 0);
    assert_eq!(
        preview_a["change_bytes"],
        json!(temporary as i64 - COMPLETE.len() as i64)
    );
    let preview_version_a = preview_a["version"]
        .as_str()
        .expect("preview version")
        .to_owned();
    assert_eq!(preview_version_a, version_a);
    assert_no_keys(&preview_version_a);

    let same_preview =
        inspection_a.preview_delete(&golden, PREVIEW_EDIT, Some(preview_version_a.as_str()))?;
    assert_no_keys(&same_preview.to_string());
    assert_eq!(
        same_preview["version"].as_str(),
        Some(preview_version_a.as_str())
    );
    assert_eq!(same_preview["sequences"], json!(PREVIEW_SEQUENCES));
    assert_eq!(same_preview["applied"], json!(false));

    assert_storage_error(
        inspection_a.preview_delete(&golden, PREVIEW_EDIT, Some("0:0")),
        "stale version; preview again",
    );

    let preview_b = inspection_b.preview_delete(&golden, PREVIEW_EDIT, None)?;
    let preview_version_b = preview_b["version"].as_str().expect("checkout B version");
    assert_ne!(preview_version_a, preview_version_b);
    assert_no_keys(preview_version_b);
    assert_storage_error(
        inspection_a.preview_delete(&golden, PREVIEW_EDIT, Some(preview_version_b)),
        "stale version; preview again",
    );
    assert_storage_error(
        inspection_b.preview_delete(&golden, PREVIEW_EDIT, Some(preview_version_a.as_str())),
        "stale version; preview again",
    );
    let same_preview_b =
        inspection_b.preview_delete(&golden, PREVIEW_EDIT, Some(preview_version_b))?;
    assert_eq!(same_preview_b["applied"], json!(false));
    assert_eq!(same_preview_b["version"].as_str(), Some(preview_version_b));

    drop(inspection_a);
    drop(inspection_b);
    assert_eq!(tree(&fixture_a.root), before_a);
    assert_eq!(tree(&fixture_b.root), before_b);
    Ok(())
}

#[test]
fn pending_marker_refuses_reads_without_changes() -> TestResult {
    let fixture = Fixture::new()?;
    let pending = br#"{"epoch":1,"before":null,"after":null,"offset":0}"#;
    let v6 = fixture.open_v6()?;
    publish(&v6, "session-pending.json", pending)?;
    drop(v6);
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    let golden = golden_id();
    let refusal = "session publication requires recovery; reopen the store";

    assert_storage_error(inspection.list_page(None, 10), refusal);
    assert_storage_error(inspection.records(&golden, 0, 10), refusal);
    assert_storage_error(
        inspection.preview_delete(&golden, PREVIEW_EDIT, None),
        refusal,
    );

    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    assert_eq!(
        fs::read(fixture.root.join("v6").join("session-pending.json"))?,
        pending
    );
    Ok(())
}

#[test]
fn busy_index_and_session_locks_refuse_without_changes() -> TestResult {
    let fixture = Fixture::new()?;
    let before = tree(&fixture.root);
    let golden = golden_id();
    let v6 = fixture.open_v6()?;
    let locks = v6.open_existing_child(OsStr::new("locks"))?;
    let lock_name = format!("{}.lock", session_hex(&golden));
    let session_guard = locks.try_guard(OsStr::new(&lock_name), true, false)?;
    let inspection = fixture.inspect(KEY_A);
    let busy = "session is in use by another writer";

    assert_eq!(inspection.list_page(None, 10)?.sessions.len(), 2);
    assert_storage_error(inspection.records(&golden, 0, 10), busy);
    assert_storage_error(inspection.preview_delete(&golden, PREVIEW_EDIT, None), busy);
    drop(session_guard);

    let index_guard = v6.try_guard(OsStr::new("index.lock"), true, false)?;
    assert_storage_error(inspection.list_page(None, 10), busy);
    assert_storage_error(inspection.records(&golden, 0, 10), busy);
    assert_storage_error(inspection.preview_delete(&golden, PREVIEW_EDIT, None), busy);
    drop(index_guard);
    drop(inspection);
    drop(locks);
    drop(v6);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn corrupt_body_is_listed_lazily_and_never_repaired() -> TestResult {
    let fixture = Fixture::corrupt_only()?;
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    let golden = golden_id();
    let invalid = "invalid session log or index";

    let page = inspection.list_page(None, 10)?;
    assert_eq!(page.sessions.len(), 1);
    assert_eq!(page.sessions[0].session.as_str(), GOLDEN);
    assert_eq!(page.sessions[0].logical_revision, 2);
    assert_eq!(page.projects, vec!["default".to_owned()]);
    assert_eq!(page.titles.get(&golden).map(String::as_str), Some(TITLE));
    assert!(page.next.is_none());

    let listed_again = inspection.list_page(None, 1)?;
    assert_eq!(listed_again.sessions.len(), 1);
    assert!(listed_again.next.is_none());

    assert_storage_error(inspection.records(&golden, 0, 10), invalid);
    assert_storage_error(
        inspection.preview_delete(&golden, PREVIEW_EDIT, None),
        invalid,
    );

    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    assert_eq!(
        fs::read(fixture.events_path(&golden))?,
        MALFORMED_COMPLETE_LINE
    );
    Ok(())
}

#[test]
fn missing_locks_fail_without_creating_entries() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();

    let lock = fixture.lock_path(&golden);
    fs::remove_file(&lock)?;
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    assert_eq!(inspection.list_page(None, 10)?.sessions.len(), 2);
    storage_error(inspection.records(&golden, 0, 10));
    storage_error(inspection.preview_delete(&golden, PREVIEW_EDIT, None));
    drop(inspection);
    assert!(!lock.exists());
    assert_eq!(tree(&fixture.root), before);

    let fixture = Fixture::new()?;
    let index_lock = fixture.root.join("v6").join("index.lock");
    fs::remove_file(&index_lock)?;
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    storage_error(inspection.list_page(None, 10));
    storage_error(inspection.records(&golden, 0, 10));
    storage_error(inspection.preview_delete(&golden, PREVIEW_EDIT, None));
    drop(inspection);
    assert!(!index_lock.exists());
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn non_default_project_binding_is_refused_without_changes() -> TestResult {
    let fixture = Fixture::non_default_project()?;
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    let golden = golden_id();
    let invalid = "invalid session log or index";

    assert_storage_error(inspection.list_page(None, 10), invalid);
    assert_storage_error(inspection.records(&golden, 0, 10), invalid);
    assert_storage_error(
        inspection.preview_delete(&golden, PREVIEW_EDIT, None),
        invalid,
    );

    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn truncated_lf_tail_reads_committed_prefix_without_mutation() -> TestResult {
    let fixture = Fixture::torn_tail()?;
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    let golden = golden_id();

    let page = inspection.list_page(None, 10)?;
    assert_eq!(page.sessions.len(), 1);
    assert_eq!(page.sessions[0].session.as_str(), GOLDEN);
    let records = inspection.records(&golden, 0, 10)?;
    assert_eq!(records["records"].as_array().expect("records").len(), 6);
    // Listing and pages can use the committed prefix, but a rewrite plan
    // must account for every byte and cannot silently discard the tail.
    assert_storage_error(
        inspection.preview_delete(&golden, PREVIEW_EDIT, None),
        "invalid session log or index",
    );

    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    assert_eq!(fs::read(fixture.events_path(&golden))?, TORN_TAIL);
    Ok(())
}
