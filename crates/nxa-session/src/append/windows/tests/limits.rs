use super::*;
use std::collections::HashSet;

const META_ROWS: usize = 700;
const META_PAGE: usize = 64;
const BIG_BATCH: usize = 256;
const BIG_SOURCES: usize = 29_000;
const BIG_TEXT_BYTES: usize = 512;
const BIG_TAIL: usize = 4;
pub(super) const INITIAL_LOG: &[u8] = br#"{"format":"nxa-session","revision":6,"session":"golden-session","generation":1,"created_at":1700000000}
{"kind":"checkpoint","record":{"session":"golden-session","revision":0,"logical_revision":1,"profile":"synthetic-profile","messages":[]}}
"#;

fn big_title() -> String {
    format!("{}…", "x".repeat(80))
}

fn publish_metadata_only(rows: usize) -> io::Result<Fixture> {
    let names: Vec<String> = (0..rows).map(|n| format!("session-{n:04}")).collect();
    let empty: &[u8] = &[];
    let sessions: Vec<SessionSpec<'_>> = names
        .iter()
        .map(|n| (n.as_str(), empty, 2, Some(TITLE)))
        .collect();
    let root = unique_root()?;
    let built = (|| -> io::Result<()> {
        let v6 = PrivateDirectory::open_or_create(&root, OsStr::new("v6"))?;
        publish(&v6, "index.lock", b"")?;
        publish(&v6, "session-index.json", &index_bytes(1, &sessions))?;
        publish(
            &v6,
            "session-projects.json",
            &bindings_bytes(&sessions, "default"),
        )?;
        Ok(())
    })();
    if let Err(error) = built {
        let _ = fs::remove_dir_all(&root);
        return Err(error);
    }
    Ok(Fixture { root })
}

pub(super) fn streamed_fixture(
    title: Option<&str>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<Fixture> {
    let fixture = Fixture::with_sessions(&[(GOLDEN, COMPLETE, 1, title)])?;
    let v6 = fixture.open_v6()?;
    let body = v6
        .open_existing_child(OsStr::new("sessions"))?
        .open_existing_child(OsStr::new(&session_hex(&golden_id())))?;
    let name = OsStr::new("events.jsonl");
    let stamp = body.open_stream(name)?.stamp()?;
    body.move_existing_new(name, stamp, OsStr::new("events.old"))?;
    let mut stage = body.stage_new()?;
    write(&mut stage)?;
    stage.publish_new(name)?;
    Ok(fixture)
}

fn publish_large_log() -> io::Result<Fixture> {
    let title = big_title();
    streamed_fixture(Some(&title), |stage| {
        stage.write_all(INITIAL_LOG)?;
        let mut bytes = INITIAL_LOG.len() as u64;
        let mut nodes = 14usize;
        let text = "x".repeat(BIG_TEXT_BYTES);
        let total = BIG_SOURCES as u64;
        let mut sequence = 0u64;
        let mut line = Vec::new();
        while sequence < total {
            let count = (total - sequence).min(BIG_BATCH as u64) as usize;
            line.clear();
            line.extend_from_slice(br#"{"kind":"source_batch","record":["#);
            for offset in 0..count {
                if offset > 0 {
                    line.push(b',');
                }
                let seq = sequence + offset as u64 + 1;
                let record = format!(
                    r#"{{"session":"golden-session","sequence":{seq},"run":"run-golden","item":{{"kind":"user_text","text":"{text}"}}}}"#
                );
                line.extend_from_slice(record.as_bytes());
            }
            line.extend_from_slice(b"]}\n");
            let line_nodes = 3 + count * 7;
            assert!(line.len() <= MAX_STORE_BYTES && line_nodes <= crate::MAX_SNAPSHOT_NODES);
            stage.write_all(&line)?;
            bytes += line.len() as u64;
            nodes += line_nodes;
            sequence += count as u64;
        }
        assert!(sequence > MAX_SOURCE_RECORDS as u64, "{sequence} sources");
        assert!(bytes > MAX_STORE_BYTES as u64, "{bytes} bytes");
        assert!(nodes > crate::MAX_SNAPSHOT_NODES, "{nodes} nodes");
        Ok(())
    })
}

#[test]
fn streamed_metadata_pages_700_rows_without_session_directories_or_body_reads() -> TestResult {
    let fixture = publish_metadata_only(META_ROWS)?;
    let v6 = fixture.root.join("v6");
    assert!(!v6.join("locks").exists() && !v6.join("sessions").exists());
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    let mut seen = HashSet::new();
    let mut cursor = None;
    loop {
        let page = inspection.list_page(cursor.as_ref(), META_PAGE)?;
        assert!(!page.sessions.is_empty(), "page must be positive");
        assert_eq!(page.sessions.len(), page.projects.len());
        assert!(page.sessions.len() <= META_PAGE);
        for meta in &page.sessions {
            assert!(seen.insert(meta.session.clone()), "duplicate session");
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), META_ROWS);
    assert!(inspection.body_reads().is_empty());
    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
#[ignore = "writes and folds a >16 MiB log with >200,000 nodes and >16,384 sources"]
fn large_log_tail_pages_and_restore_reach_the_end_without_a_cold_prefix_scan() -> TestResult {
    let fixture = publish_large_log()?;
    let golden = golden_id();
    let log_len = fs::metadata(fixture.events_path(&golden))?.len();
    assert!(log_len > MAX_STORE_BYTES as u64);
    let inspection = fixture.inspect(KEY_A);
    let last = BIG_SOURCES as u64;
    let first_tail = last - BIG_TAIL as u64 + 1;
    let expected: Vec<u64> = (first_tail..=last).collect();
    let cold = inspection.records(&golden, first_tail - 1, BIG_TAIL)?;
    let rows = cold["records"].as_array().expect("cold tail rows");
    assert_eq!(rows.len(), BIG_TAIL);
    for (row, seq) in rows.iter().zip(first_tail..=last) {
        assert_eq!(row["sequence"].as_u64(), Some(seq));
    }
    assert!(cold["next_after"].is_null());
    let cold_reads = inspection.body_reads();
    assert!(cold_reads.iter().any(|&(offset, _)| offset == 0));
    let hits = inspection.cache_hits();
    let warm = inspection.records(&golden, first_tail - 1, BIG_TAIL)?;
    assert_eq!(warm["records"], cold["records"]);
    assert_eq!(warm["version"], cold["version"]);
    assert_eq!(inspection.cache_hits(), hits + 1);
    let warm_reads = inspection.body_reads();
    assert!(!warm_reads.is_empty() && warm_reads.iter().all(|&(offset, _)| offset > 0));
    let hits = inspection.cache_hits();
    let (window, omitted) =
        inspection.restore_window(&golden, BIG_TAIL, BIG_TAIL * BIG_TEXT_BYTES)?;
    assert_eq!(inspection.cache_hits(), hits + 1);
    assert_eq!(omitted, BIG_SOURCES - BIG_TAIL);
    let window_sequences: Vec<_> = window.iter().map(|r| r.sequence()).collect();
    assert_eq!(window_sequences, expected);
    let restore_reads = inspection.body_reads();
    assert!(!restore_reads.is_empty() && restore_reads.iter().all(|&(offset, _)| offset > 0));
    let warm_used: u64 = warm_reads.iter().map(|&(_, n)| n as u64).sum();
    let restore_used: u64 = restore_reads.iter().map(|&(_, n)| n as u64).sum();
    assert!(warm_used + restore_used < log_len);
    Ok(())
}

#[test]
#[ignore = "writes a >16 MiB synthetic log line"]
fn oversized_individual_line_is_rejected_without_mutating_storage() -> TestResult {
    let fixture = streamed_fixture(None, |stage| {
        stage.write_all(INITIAL_LOG)?;
        let chunk = vec![b'x'; 64 * 1024];
        for _ in 0..=(MAX_STORE_BYTES / chunk.len()) {
            stage.write_all(&chunk)?;
        }
        stage.write_all(b"\n")?;
        Ok(())
    })?;
    let golden = golden_id();
    assert!(fs::metadata(fixture.events_path(&golden))?.len() > MAX_STORE_BYTES as u64);
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    let listed = inspection.list_page(None, 10)?;
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].session.as_str(), GOLDEN);
    assert!(inspection.body_reads().is_empty());
    let expected = "session log record exceeds the document limit";
    for error in [
        inspection.records(&golden, 0, 10).unwrap_err(),
        inspection
            .restore_window(&golden, BIG_TAIL, 4096)
            .unwrap_err(),
        inspection.preview_delete(&golden, &[1], None).unwrap_err(),
    ] {
        assert_eq!(error.category(), ErrorCategory::ResourceLimit);
        assert_eq!(error.message(), expected);
    }
    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}
