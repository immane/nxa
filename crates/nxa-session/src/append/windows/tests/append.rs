use super::*;

const UNFINISHED_INTENT: &[u8] = include_bytes!("../../fixtures/unfinished_intent.jsonl");
const UNFINISHED_RESOLVED: &[u8] =
    include_bytes!("../../fixtures/unfinished_intent_resolved.jsonl");
const UNFINISHED_CONFLICT: &[u8] =
    include_bytes!("../../fixtures/unfinished_conflicting_intent.jsonl");
const CONFLICT_SOURCE: &[u8] = include_bytes!("../../fixtures/conflicting_source.jsonl");
const CONFLICT_INTENT: &[u8] = include_bytes!("../../fixtures/conflicting_intent.jsonl");
const CONFLICT_OUTCOME: &[u8] = include_bytes!("../../fixtures/conflicting_outcome.jsonl");
const STALE_CHECKPOINT: &[u8] = include_bytes!("../../fixtures/stale_checkpoint.jsonl");
const UNFINISHED_TITLE: &str = "Unfinished synthetic prompt";
const PENDING: &[u8] = br#"{"epoch":1,"before":null,"after":null,"offset":0}"#;
const PENDING_ERR: &str = "session publication requires recovery; reopen the store";
const BUSY_REFUSAL: &str = "session is in use by another writer";
const NEXT_BATCH: &[u8] = br#"{"kind":"source_batch","record":[{"session":"golden-session","sequence":7,"run":"run-golden","item":{"kind":"user_text","text":"Third synthetic prompt"}}]}
"#;
const FIRST_BATCH: &[u8] = br#"{"kind":"source_batch","record":[{"session":"golden-session","sequence":1,"run":"run-golden","item":{"kind":"user_text","text":"First prompt"}}]}
"#;
const NEXT_INTENT: &[u8] = br#"{"kind":"intent","record":{"run":"run-golden","call":"call-next","tool":"host_write","tool_revision":0,"args":"{}","scope":"write"}}
"#;
const NEXT_OUTCOME: &[u8] = br#"{"kind":"outcome","record":{"run":"run-golden","call":"call-next","status":"succeeded","effect":"known_applied","evidence":"host_observed","truncated":false}}
"#;
const NEXT_CHECKPOINT: &[u8] = br#"{"kind":"checkpoint","record":{"session":"golden-session","revision":0,"logical_revision":3,"profile":"synthetic-profile","messages":[]}}
"#;
const EMPTY_LOG: &[u8] = br#"{"format":"nxa-session","revision":6,"session":"golden-session","generation":1,"created_at":1700000000}
{"kind":"checkpoint","record":{"session":"golden-session","revision":0,"logical_revision":0,"profile":"synthetic-profile","messages":[]}}
"#;

fn added<'a>(base: &[u8], full: &'a [u8]) -> &'a [u8] {
    assert!(full.starts_with(base));
    &full[base.len()..]
}

fn events(fixture: &Fixture, id: &SessionId) -> io::Result<Vec<u8>> {
    fs::read(fixture.events_path(id))
}

fn refused_unchanged(fixture: &Fixture, bytes: &[u8]) {
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    storage_error(inspection.probe_append(&golden_id(), bytes));
    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
}

#[test]
fn probe_append_appends_retries_and_refreshes_records_across_two_reopens() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let before = inspection.records(&golden, 0, 10)?;
    assert_eq!(before["records"].as_array().expect("records").len(), 6);
    let old = before["version"].as_str().expect("version").to_owned();
    assert!(inspection.probe_append(&golden, NEXT_BATCH)?);
    let expected = [COMPLETE, NEXT_BATCH].concat();
    assert_eq!(events(&fixture, &golden)?, expected);
    assert!(!inspection.probe_append(&golden, NEXT_BATCH)?);
    assert_eq!(events(&fixture, &golden)?, expected);
    let after = inspection.records(&golden, 0, 10)?;
    let rows = after["records"].as_array().expect("records");
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[6]["sequence"].as_u64(), Some(7));
    assert_eq!(rows[6]["preview"].as_str(), Some("Third synthetic prompt"));
    let version = after["version"].as_str().expect("version");
    assert_ne!(version, old.as_str());
    let version = version.to_owned();
    drop(inspection);
    for _ in 0..2 {
        let reopened = fixture.inspect(KEY_A);
        let records = reopened.records(&golden, 0, 10)?;
        assert_eq!(records["records"].as_array().expect("records").len(), 7);
        assert_eq!(records["records"][6]["sequence"].as_u64(), Some(7));
        assert_eq!(records["version"].as_str(), Some(version.as_str()));
    }
    Ok(())
}

#[test]
fn probe_append_accepts_operations_and_rejects_checkpoints_and_title_changes() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    assert!(inspection.probe_append(&golden, NEXT_INTENT)?);
    assert!(!inspection.probe_append(&golden, NEXT_INTENT)?);
    assert!(inspection.probe_append(&golden, NEXT_OUTCOME)?);
    assert!(!inspection.probe_append(&golden, NEXT_OUTCOME)?);
    let expected = [COMPLETE, NEXT_INTENT, NEXT_OUTCOME].concat();
    assert_eq!(events(&fixture, &golden)?, expected);
    storage_error(inspection.probe_append(&golden, NEXT_CHECKPOINT));
    assert_eq!(events(&fixture, &golden)?, expected);
    let empty = Fixture::with_sessions(&[(GOLDEN, EMPTY_LOG, 0, None)])?;
    assert_eq!(
        empty.inspect(KEY_A).records(&golden, 0, 1)?["records"],
        json!([])
    );
    refused_unchanged(&empty, FIRST_BATCH);
    Ok(())
}

#[test]
fn only_host_observed_pre_dispatch_failures_can_skip_intent() -> TestResult {
    let fixture = Fixture::new()?;
    let inspection = fixture.inspect(KEY_A);
    let id = golden_id();
    storage_error(inspection.probe_append(&id, NEXT_OUTCOME));
    let reported = crate::append::log::encode_event(
        "outcome",
        json!({
            "run": "run-golden", "call": "call-next", "status": "denied",
            "effect": "not_started", "evidence": "plugin_reported", "truncated": false
        }),
    )?;
    storage_error(inspection.probe_append(&id, &reported));
    assert_eq!(events(&fixture, &id)?, COMPLETE);
    for status in ["denied", "failed"] {
        let event = crate::append::log::encode_event(
            "outcome",
            json!({
                "run": "run-golden", "call": "call-next", "status": status,
                "effect": "not_started", "evidence": "host_observed", "truncated": false
            }),
        )?;
        let fixture = Fixture::new()?;
        let inspection = fixture.inspect(KEY_A);
        assert!(inspection.probe_append(&id, &event)?);
        assert!(!inspection.probe_append(&id, &event)?);
        storage_error(inspection.probe_append(&id, NEXT_INTENT));
        assert_eq!(events(&fixture, &id)?, [COMPLETE, &event].concat());
    }
    Ok(())
}

#[test]
fn probe_append_resolves_unfinished_intent_and_rejects_conflicting_retries() -> TestResult {
    let fixture =
        Fixture::with_sessions(&[(GOLDEN, UNFINISHED_INTENT, 1, Some(UNFINISHED_TITLE))])?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let outcome = added(UNFINISHED_INTENT, UNFINISHED_RESOLVED);
    assert!(inspection.probe_append(&golden, outcome)?);
    assert_eq!(events(&fixture, &golden)?, UNFINISHED_RESOLVED);
    assert!(!inspection.probe_append(&golden, outcome)?);
    storage_error(inspection.probe_append(&golden, added(UNFINISHED_INTENT, UNFINISHED_CONFLICT)));
    assert_eq!(events(&fixture, &golden)?, UNFINISHED_RESOLVED);
    let records = inspection.records(&golden, 0, 10)?;
    assert_eq!(records["records"].as_array().expect("records").len(), 2);
    for full in [CONFLICT_SOURCE, CONFLICT_INTENT, CONFLICT_OUTCOME] {
        refused_unchanged(&Fixture::new()?, added(COMPLETE, full));
    }
    Ok(())
}

#[test]
fn probe_append_repairs_torn_tail_only_after_a_valid_event() -> TestResult {
    let fixture = Fixture::torn_tail()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    for bad in [
        &NEXT_BATCH[..NEXT_BATCH.len() - 1],
        b"{\"kind\":\"intent\"}\n".as_slice(),
    ] {
        storage_error(inspection.probe_append(&golden, bad));
        assert_eq!(events(&fixture, &golden)?, TORN_TAIL);
    }
    assert!(inspection.probe_append(&golden, NEXT_BATCH)?);
    let expected = [COMPLETE, NEXT_BATCH].concat();
    assert_eq!(events(&fixture, &golden)?, expected);
    assert!(!inspection.probe_append(&golden, NEXT_BATCH)?);
    assert_eq!(events(&fixture, &golden)?, expected);
    Ok(())
}

#[test]
fn probe_append_refuses_pending_missing_lock_and_busy_readers() -> TestResult {
    let golden = golden_id();
    let fixture = Fixture::new()?;
    let v6 = fixture.open_v6()?;
    publish(&v6, "session-pending.json", PENDING)?;
    drop(v6);
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);
    assert_storage_error(inspection.probe_append(&golden, NEXT_BATCH), PENDING_ERR);
    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    let fixture = Fixture::new()?;
    fs::remove_file(fixture.lock_path(&golden))?;
    refused_unchanged(&fixture, NEXT_BATCH);
    assert!(!fixture.lock_path(&golden).exists());
    let fixture = Fixture::new()?;
    let v6 = fixture.open_v6()?;
    let locks = v6.open_existing_child(OsStr::new("locks"))?;
    let lock = format!("{}.lock", session_hex(&golden));
    let guard = locks.try_guard(OsStr::new(&lock), false, false)?;
    let inspection = fixture.inspect(KEY_A);
    assert_storage_error(inspection.probe_append(&golden, NEXT_BATCH), BUSY_REFUSAL);
    assert_eq!(events(&fixture, &golden)?, COMPLETE);
    drop(guard);
    assert!(inspection.probe_append(&golden, NEXT_BATCH)?);
    drop((inspection, locks, v6));
    Ok(())
}

#[test]
fn probe_append_refuses_active_stream_corrupt_stale_and_invalid_records() -> TestResult {
    let golden = golden_id();
    let fixture = Fixture::new()?;
    let v6 = fixture.open_v6()?;
    let sessions = v6.open_existing_child(OsStr::new("sessions"))?;
    let body = sessions.open_existing_child(OsStr::new(&session_hex(&golden)))?;
    let stream = body.open_stream(OsStr::new("events.jsonl"))?;
    let inspection = fixture.inspect(KEY_A);
    storage_error(inspection.probe_append(&golden, NEXT_BATCH));
    assert_eq!(events(&fixture, &golden)?, COMPLETE);
    drop(stream);
    assert!(inspection.probe_append(&golden, NEXT_BATCH)?);
    let expected = [COMPLETE, NEXT_BATCH].concat();
    assert_eq!(events(&fixture, &golden)?, expected);
    drop((inspection, body, sessions, v6));
    for bytes in [MALFORMED_COMPLETE_LINE, STALE_CHECKPOINT] {
        let fixture = Fixture::with_sessions(&[(GOLDEN, bytes, 2, Some(TITLE))])?;
        refused_unchanged(&fixture, NEXT_BATCH);
    }
    let fixture = Fixture::new()?;
    let two = [NEXT_BATCH, NEXT_BATCH].concat();
    for bad in [
        &NEXT_BATCH[..NEXT_BATCH.len() - 1],
        two.as_slice(),
        b"{\"kind\":\"source_batch\",\"record\":[]}\n".as_slice(),
        b"{}\n".as_slice(),
    ] {
        refused_unchanged(&fixture, bad);
    }
    Ok(())
}
