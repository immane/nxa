use super::*;

const PENDING_MARKER: &[u8] = br#"{"epoch":1,"before":null,"after":null,"offset":0}"#;
const INVALID_LOG: &str = "invalid session log or index";
const PENDING_REFUSAL: &str = "session publication requires recovery; reopen the store";
const BUSY_LOCK: &str = "session is in use by another writer";

fn warm(inspection: &WindowsHistoryInspection, id: &SessionId) -> TestResult {
    let first = inspection.records(id, 0, 3)?;
    assert_eq!(inspection.cache_hits(), 0);
    assert_eq!(first["next_after"].as_u64(), Some(3));
    assert_eq!(first["records"].as_array().expect("first page").len(), 3);
    assert_eq!(first["records"][0]["sequence"].as_u64(), Some(1));

    let second = inspection.records(id, 3, 3)?;
    assert_eq!(inspection.cache_hits(), 1);
    assert!(second["next_after"].is_null());
    assert_eq!(second["records"].as_array().expect("second page").len(), 3);
    assert_eq!(second["records"][0]["sequence"].as_u64(), Some(4));
    assert_eq!(second["version"], first["version"]);
    Ok(())
}

fn replace(directory: &PrivateDirectory, name: &str, bytes: &[u8]) -> io::Result<()> {
    let stamp = directory.open_stream(OsStr::new(name))?.stamp()?;
    let backup = format!("{name}.old");
    directory.move_existing_new(OsStr::new(name), stamp, OsStr::new(&backup))?;
    publish(directory, name, bytes)
}

#[test]
fn records_cache_is_cold_then_warm_and_idle_locks_are_exclusive() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);

    warm(&inspection, &golden)?;

    let v6 = fixture.open_v6()?;
    let locks = v6.open_existing_child(OsStr::new("locks"))?;
    let lock_name = format!("{}.lock", session_hex(&golden));
    let session = locks.try_guard(OsStr::new(&lock_name), true, false)?;
    let index = v6.try_guard(OsStr::new("index.lock"), true, false)?;
    drop(index);
    drop(session);
    Ok(())
}

#[test]
fn warm_cache_refuses_pending_marker_and_lock_contention() -> TestResult {
    let golden = golden_id();

    let fixture = Fixture::new()?;
    let inspection = fixture.inspect(KEY_A);
    warm(&inspection, &golden)?;
    let hits = inspection.cache_hits();
    let v6 = fixture.open_v6()?;
    publish(&v6, "session-pending.json", PENDING_MARKER)?;
    assert_storage_error(inspection.records(&golden, 0, 10), PENDING_REFUSAL);
    assert_eq!(inspection.cache_hits(), hits);
    assert_eq!(
        fs::read(fixture.root.join("v6").join("session-pending.json"))?,
        PENDING_MARKER
    );
    drop(inspection);
    drop(v6);
    drop(fixture);

    let fixture = Fixture::new()?;
    let inspection = fixture.inspect(KEY_A);
    warm(&inspection, &golden)?;
    let hits = inspection.cache_hits();
    let v6 = fixture.open_v6()?;
    let locks = v6.open_existing_child(OsStr::new("locks"))?;
    let session = locks.try_guard(
        OsStr::new(&format!("{}.lock", session_hex(&golden))),
        true,
        false,
    )?;
    assert_storage_error(inspection.records(&golden, 0, 10), BUSY_LOCK);
    assert_eq!(inspection.cache_hits(), hits);
    drop(session);
    let index = v6.try_guard(OsStr::new("index.lock"), true, false)?;
    assert_storage_error(inspection.records(&golden, 0, 10), BUSY_LOCK);
    assert_eq!(inspection.cache_hits(), hits);
    drop(index);
    drop(inspection);
    drop(locks);
    drop(v6);
    Ok(())
}

#[test]
fn replaced_same_length_object_and_corrupt_complete_line_never_return_stale_state() -> TestResult {
    let golden = golden_id();

    let fixture = Fixture::new()?;
    let inspection = fixture.inspect(KEY_A);
    warm(&inspection, &golden)?;
    let hits = inspection.cache_hits();

    let mut corrupt = COMPLETE.to_vec();
    let close = corrupt.len() - 2;
    assert_eq!(corrupt[close], b'}');
    corrupt[close] = b']';
    assert_eq!(corrupt.len(), COMPLETE.len());
    assert_ne!(corrupt, COMPLETE);

    let v6 = fixture.open_v6()?;
    let sessions = v6.open_existing_child(OsStr::new("sessions"))?;
    let body = sessions.open_existing_child(OsStr::new(&session_hex(&golden)))?;
    let original = body.open_stream(OsStr::new("events.jsonl"))?.stamp()?;
    body.move_existing_new(
        OsStr::new("events.jsonl"),
        original,
        OsStr::new("events.old"),
    )?;
    publish(&body, "events.jsonl", &corrupt)?;
    let replacement = body.open_stream(OsStr::new("events.jsonl"))?.stamp()?;
    assert_eq!(replacement.size(), original.size());
    assert_ne!(replacement.identity(), original.identity());

    assert_storage_error(inspection.records(&golden, 0, 10), INVALID_LOG);
    assert_eq!(inspection.cache_hits(), hits);
    assert_eq!(fs::read(fixture.events_path(&golden))?, corrupt);
    drop(inspection);
    drop(body);
    drop(sessions);
    drop(v6);
    drop(fixture);

    let fixture = Fixture::new()?;
    let inspection = fixture.inspect(KEY_A);
    warm(&inspection, &golden)?;
    let hits = inspection.cache_hits();
    let v6 = fixture.open_v6()?;
    let sessions = v6.open_existing_child(OsStr::new("sessions"))?;
    let body = sessions.open_existing_child(OsStr::new(&session_hex(&golden)))?;
    replace(&body, "events.jsonl", MALFORMED_COMPLETE_LINE)?;
    assert_storage_error(inspection.records(&golden, 0, 10), INVALID_LOG);
    assert_eq!(inspection.cache_hits(), hits);
    assert_eq!(
        fs::read(fixture.events_path(&golden))?,
        MALFORMED_COMPLETE_LINE
    );
    Ok(())
}

#[test]
fn altered_binding_and_metadata_invalidate_on_reopen() -> TestResult {
    let golden = golden_id();
    let single = [(GOLDEN, COMPLETE, 2, Some(TITLE))];

    let fixture = Fixture::with_sessions(&single)?;
    let inspection = fixture.inspect(KEY_A);
    warm(&inspection, &golden)?;
    let v6 = fixture.open_v6()?;
    replace(
        &v6,
        "session-projects.json",
        &bindings_bytes(&single, "project-1"),
    )?;
    assert_storage_error(inspection.records(&golden, 0, 10), INVALID_LOG);
    assert_eq!(inspection.cache_hits(), 1);
    drop(inspection);
    let reopened = fixture.inspect(KEY_A);
    assert_storage_error(reopened.records(&golden, 0, 10), INVALID_LOG);
    assert_eq!(reopened.cache_hits(), 0);
    drop(reopened);
    drop(v6);
    drop(fixture);

    let fixture = Fixture::with_sessions(&single)?;
    let inspection = fixture.inspect(KEY_A);
    warm(&inspection, &golden)?;
    let v6 = fixture.open_v6()?;
    replace(
        &v6,
        "session-index.json",
        &index_bytes(1, &[(GOLDEN, COMPLETE, 3, Some(TITLE))]),
    )?;
    assert_storage_error(inspection.records(&golden, 0, 10), INVALID_LOG);
    assert_eq!(inspection.cache_hits(), 1);
    drop(inspection);
    let reopened = fixture.inspect(KEY_A);
    assert_storage_error(reopened.records(&golden, 0, 10), INVALID_LOG);
    assert_eq!(reopened.cache_hits(), 0);
    Ok(())
}

#[test]
fn warm_tail_skips_the_cold_prefix() -> TestResult {
    let golden = golden_id();
    let mut log = COMPLETE.to_vec();
    let mut sequence = 6u64;
    for _ in 0..3 {
        let mut batch = br#"{"kind":"source_batch","record":["#.to_vec();
        for index in 0..128 {
            sequence += 1;
            if index > 0 {
                batch.push(b',');
            }
            let text = format!(
                "Warm tail prompt {sequence:03} keeps the synthetic log past sixty-four kilobytes while the cold prefix stays unread; deterministic padding keeps this tail batch comfortably large."
            );
            let record = serde_json::json!({
                "session": GOLDEN,
                "sequence": sequence,
                "run": "run-golden",
                "item": {"kind": "user_text", "text": text},
            });
            batch.extend_from_slice(record.to_string().as_bytes());
        }
        batch.extend_from_slice(b"]}\n");
        log.extend_from_slice(&batch);
    }
    assert_eq!(sequence, 390);
    assert!(log.len() > 64 * 1024);

    let fixture = Fixture::with_sessions(&[(GOLDEN, log.as_slice(), 2, Some(TITLE))])?;
    let inspection = fixture.inspect(KEY_A);
    let listed = inspection.list_page(None, 10)?;
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].session.as_str(), GOLDEN);
    assert_eq!(listed.sessions[0].logical_revision, 2);
    assert_eq!(listed.projects, vec!["default".to_owned()]);
    assert_eq!(listed.titles.get(&golden).map(String::as_str), Some(TITLE));
    assert!(inspection.body_reads().is_empty());

    let cold = inspection.records(&golden, 384, 4)?;
    let cold_sequences: Vec<_> = cold["records"]
        .as_array()
        .expect("cold tail page")
        .iter()
        .map(|row| row["sequence"].as_u64().expect("cold sequence"))
        .collect();
    assert_eq!(cold_sequences, vec![385, 386, 387, 388]);
    let cold_reads = inspection.body_reads();
    assert_eq!(cold_reads.first().map(|&(offset, _)| offset), Some(0));

    let warm = inspection.records(&golden, 384, 4)?;
    assert_eq!(warm["records"], cold["records"]);
    assert_eq!(warm["version"], cold["version"]);
    assert_eq!(inspection.cache_hits(), 1);
    let warm_reads = inspection.body_reads();
    assert!(!warm_reads.is_empty());
    assert!(warm_reads.iter().all(|&(offset, _)| offset > 0));

    let (window, omitted) = inspection.restore_window(&golden, 4, 4096)?;
    assert_eq!(omitted, 386);
    assert_eq!(
        window
            .iter()
            .map(|record| record.sequence())
            .collect::<Vec<_>>(),
        vec![387, 388, 389, 390]
    );
    let window_reads = inspection.body_reads();
    assert!(!window_reads.is_empty());
    assert!(window_reads.iter().all(|&(offset, _)| offset > 0));
    let total: usize = warm_reads
        .iter()
        .chain(window_reads.iter())
        .map(|&(_, count)| count)
        .sum();
    assert!(total < log.len(), "{total} >= {}", log.len());
    Ok(())
}
