use super::*;

const EXACT_RETRIES: &[u8] = include_bytes!("../../fixtures/exact_retries.jsonl");
const OTHER_SESSION: &str = "silver-session";
const STALE_VERSION: &str = "stale version; preview again";
const BUSY: &str = "session is in use by another writer";
const OCCUPIED_STAGE: &[u8] = b"occupied events.new\n";

fn raw_lines(bytes: &[u8]) -> Vec<&[u8]> {
    assert!(
        bytes.is_empty() || bytes.ends_with(b"\n"),
        "fixture lines must be LF-terminated"
    );
    bytes.split_inclusive(|byte| *byte == b'\n').collect()
}

fn parse_line(line: &[u8]) -> serde_json::Value {
    serde_json::from_slice(line).expect("valid synthetic JSON line")
}

fn line_kind(value: &serde_json::Value) -> Option<&str> {
    value.get("kind").and_then(|kind| kind.as_str())
}

fn evidence_lines(bytes: &[u8]) -> Vec<&[u8]> {
    raw_lines(bytes)
        .into_iter()
        .filter(|line| {
            let value = parse_line(line);
            matches!(line_kind(&value), Some("intent" | "outcome"))
        })
        .collect()
}

fn source_records(bytes: &[u8]) -> Vec<serde_json::Value> {
    let mut records = Vec::new();
    for line in raw_lines(bytes) {
        let value = parse_line(line);
        if line_kind(&value) == Some("source_batch") {
            records.extend(
                value["record"]
                    .as_array()
                    .expect("source batch record array")
                    .iter()
                    .cloned(),
            );
        }
    }
    records
}

fn stage_path(fixture: &Fixture, id: &SessionId) -> PathBuf {
    fixture.events_path(id).with_file_name("events.new")
}

fn assert_only_stage_added(
    fixture: &Fixture,
    id: &SessionId,
    before: &[(PathBuf, Option<Vec<u8>>)],
) -> io::Result<Vec<u8>> {
    let stage = stage_path(fixture, id);
    let staged = fs::read(&stage)?;
    let relative = stage
        .strip_prefix(&fixture.root)
        .expect("stage lies inside fixture")
        .to_path_buf();
    let mut remaining = Vec::new();
    let mut matched = false;
    for (path, contents) in tree(&fixture.root) {
        if path == relative {
            assert!(!matched, "duplicate stage entry");
            matched = true;
            assert_eq!(contents.as_deref(), Some(staged.as_slice()));
        } else {
            remaining.push((path, contents));
        }
    }
    assert!(matched, "events.new was not staged");
    assert_eq!(remaining.as_slice(), before);
    Ok(staged)
}

fn assert_refused_unchanged(
    fixture: &Fixture,
    before: &[(PathBuf, Option<Vec<u8>>)],
    result: Result<(), AgentError>,
) -> AgentError {
    let error = storage_error(result);
    assert_eq!(tree(&fixture.root), before);
    error
}

fn preview_version(
    inspection: &WindowsHistoryInspection,
    id: &SessionId,
    selected: &[u64],
) -> Result<String, AgentError> {
    let preview = inspection.preview_delete(id, selected, None)?;
    assert_eq!(preview["applied"], json!(false));
    Ok(preview["version"]
        .as_str()
        .expect("preview version")
        .to_owned())
}

#[test]
fn probe_rewrite_stages_valid_preview_with_fresh_generation_and_renumbered_sources() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let before = tree(&fixture.root);

    let preview = inspection.preview_delete(&golden, &[3], None)?;
    assert_eq!(preview["applied"], json!(false));
    assert_eq!(preview["sequences"], json!([3, 4]));
    assert_eq!(preview["original_bytes"], json!(COMPLETE.len() as u64));
    let version = preview["version"]
        .as_str()
        .expect("preview version")
        .to_owned();
    assert_eq!(tree(&fixture.root), before);
    assert!(!stage_path(&fixture, &golden).exists());

    inspection.probe_rewrite(&golden, &[3], &version)?;

    assert_eq!(fs::read(fixture.events_path(&golden))?, COMPLETE);
    let staged = assert_only_stage_added(&fixture, &golden, &before)?;
    let staged_lines = raw_lines(&staged);
    let kinds: Vec<_> = staged_lines
        .iter()
        .map(|line| {
            let value = parse_line(line);
            line_kind(&value).unwrap_or("header").to_owned()
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            "header",
            "checkpoint",
            "source_batch",
            "intent",
            "outcome",
            "source_batch"
        ]
    );

    let header = parse_line(staged_lines[0]);
    assert_eq!(header["format"], json!("nxa-session"));
    assert_eq!(header["revision"], json!(6));
    assert_eq!(header["session"], json!(GOLDEN));
    assert_eq!(header["generation"], json!(2));

    let checkpoint = parse_line(staged_lines[1]);
    assert_eq!(checkpoint["kind"], json!("checkpoint"));
    let record = &checkpoint["record"];
    assert_eq!(record["session"], json!(GOLDEN));
    assert_eq!(record["revision"], json!(0));
    assert_eq!(record["logical_revision"], json!(3));
    assert_eq!(record["profile"], json!("synthetic-profile"));
    assert_eq!(
        record["messages"],
        json!([
            {"source": "user", "text": "  Second   exchange  ", "complete": true},
            {"source": "assistant", "text": "Second reply", "complete": true}
        ])
    );

    let removed: Vec<u64> = preview["sequences"]
        .as_array()
        .expect("preview sequences")
        .iter()
        .map(|sequence| sequence.as_u64().expect("sequence number"))
        .collect();
    assert_eq!(removed, vec![3, 4]);
    let retained: Vec<_> = source_records(COMPLETE)
        .into_iter()
        .filter(|record| !removed.contains(&record["sequence"].as_u64().expect("source sequence")))
        .collect();
    let staged_sources = source_records(&staged);
    assert_eq!(staged_sources.len(), retained.len());
    assert_eq!(staged_sources.len(), 4);
    for (index, (staged_record, original_record)) in
        staged_sources.iter().zip(&retained).enumerate()
    {
        let sequence = index as u64 + 1;
        assert_eq!(staged_record["sequence"], json!(sequence));
        let mut expected = original_record.clone();
        expected["sequence"] = json!(sequence);
        assert_eq!(staged_record, &expected);
    }

    let original_evidence = evidence_lines(COMPLETE);
    let staged_evidence = evidence_lines(&staged);
    assert_eq!(original_evidence.len(), 2);
    assert_eq!(staged_evidence, original_evidence);
    Ok(())
}

#[test]
fn probe_rewrite_preserves_duplicate_operation_evidence_byte_for_byte() -> TestResult {
    let fixture = Fixture::with_sessions(&[(GOLDEN, EXACT_RETRIES, 2, Some(TITLE))])?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let before = tree(&fixture.root);

    let preview = inspection.preview_delete(&golden, &[3], None)?;
    assert_eq!(preview["applied"], json!(false));
    assert_eq!(preview["sequences"], json!([3, 4]));
    let version = preview["version"]
        .as_str()
        .expect("preview version")
        .to_owned();
    assert_eq!(tree(&fixture.root), before);

    inspection.probe_rewrite(&golden, &[3], &version)?;

    assert_eq!(fs::read(fixture.events_path(&golden))?, EXACT_RETRIES);
    let staged = assert_only_stage_added(&fixture, &golden, &before)?;
    let staged_lines = raw_lines(&staged);
    let header = parse_line(staged_lines[0]);
    assert_eq!(header["revision"], json!(6));
    assert_eq!(header["generation"], json!(2));
    let checkpoint = parse_line(staged_lines[1]);
    assert_eq!(checkpoint["record"]["logical_revision"], json!(3));

    let original_evidence = evidence_lines(EXACT_RETRIES);
    let staged_evidence = evidence_lines(&staged);
    assert_eq!(original_evidence.len(), 4);
    assert_eq!(staged_evidence, original_evidence);
    assert_eq!(staged_evidence[0], staged_evidence[2]);
    assert_eq!(staged_evidence[1], staged_evidence[3]);

    let staged_sources = source_records(&staged);
    let sequences: Vec<_> = staged_sources
        .iter()
        .map(|record| record["sequence"].as_u64().expect("source sequence"))
        .collect();
    assert_eq!(sequences, vec![1, 2, 3, 4]);
    Ok(())
}

#[test]
fn probe_rewrite_rejects_stale_preview_after_append_without_changes() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let preview = inspection.preview_delete(&golden, &[3], None)?;
    let version = preview["version"]
        .as_str()
        .expect("preview version")
        .to_owned();

    assert!(inspection.probe_append(&golden, NEXT_BATCH)?);
    let appended = [COMPLETE, NEXT_BATCH].concat();
    assert_eq!(fs::read(fixture.events_path(&golden))?, appended);
    let before = tree(&fixture.root);
    let error = assert_refused_unchanged(
        &fixture,
        &before,
        inspection.probe_rewrite(&golden, &[3], &version),
    );
    assert_eq!(error.message(), STALE_VERSION);
    assert!(!stage_path(&fixture, &golden).exists());
    Ok(())
}

#[test]
fn identical_body_replacement_invalidates_preview() -> TestResult {
    let fixture = Fixture::new()?;
    let id = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let version = preview_version(&inspection, &id, PREVIEW_EDIT)?;
    let body = fixture
        .open_v6()?
        .open_existing_child(OsStr::new("sessions"))?
        .open_existing_child(OsStr::new(&session_hex(&id)))?;
    let name = OsStr::new("events.jsonl");
    let original = body.open_stream(name)?.stamp()?;
    body.move_existing_new(name, original, OsStr::new("events.old"))?;
    publish(&body, "events.jsonl", COMPLETE)?;
    let before = tree(&fixture.root);
    assert_storage_error(
        inspection.probe_rewrite(&id, PREVIEW_EDIT, &version),
        STALE_VERSION,
    );
    assert_ne!(preview_version(&inspection, &id, PREVIEW_EDIT)?, version);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn probe_rewrite_rejects_cross_session_versions_without_changes() -> TestResult {
    let other = String::from_utf8(COMPLETE.to_vec())
        .expect("fixture is UTF-8")
        .replace(GOLDEN, OTHER_SESSION)
        .into_bytes();
    let fixture = Fixture::with_sessions(&[
        (GOLDEN, COMPLETE, 2, Some(TITLE)),
        (OTHER_SESSION, other.as_slice(), 2, Some(TITLE)),
    ])?;
    let golden = golden_id();
    let other_id = SessionId::new(OTHER_SESSION).expect("fixture session ID");
    let inspection = fixture.inspect(KEY_A);
    let before = tree(&fixture.root);

    let golden_version = preview_version(&inspection, &golden, PREVIEW_EDIT)?;
    let other_version = preview_version(&inspection, &other_id, PREVIEW_EDIT)?;
    assert_ne!(golden_version, other_version);
    assert_eq!(tree(&fixture.root), before);

    let error = assert_refused_unchanged(
        &fixture,
        &before,
        inspection.probe_rewrite(&other_id, PREVIEW_EDIT, &golden_version),
    );
    assert_eq!(error.message(), STALE_VERSION);
    let error = assert_refused_unchanged(
        &fixture,
        &before,
        inspection.probe_rewrite(&golden, PREVIEW_EDIT, &other_version),
    );
    assert_eq!(error.message(), STALE_VERSION);
    assert!(!stage_path(&fixture, &golden).exists());
    assert!(!stage_path(&fixture, &other_id).exists());
    Ok(())
}

#[test]
fn probe_rewrite_rejects_cross_checkout_versions_without_changes() -> TestResult {
    let fixture_a = Fixture::new()?;
    let fixture_b = Fixture::new()?;
    let before_a = tree(&fixture_a.root);
    let before_b = tree(&fixture_b.root);
    let golden = golden_id();
    let inspection_a = fixture_a.inspect(KEY_A);
    let inspection_b = fixture_b.inspect(KEY_B);
    let version_a = preview_version(&inspection_a, &golden, PREVIEW_EDIT)?;
    let version_b = preview_version(&inspection_b, &golden, PREVIEW_EDIT)?;
    assert_ne!(version_a, version_b);
    assert_eq!(tree(&fixture_a.root), before_a);
    assert_eq!(tree(&fixture_b.root), before_b);

    let error = assert_refused_unchanged(
        &fixture_b,
        &before_b,
        inspection_b.probe_rewrite(&golden, PREVIEW_EDIT, &version_a),
    );
    assert_eq!(error.message(), STALE_VERSION);
    let error = assert_refused_unchanged(
        &fixture_a,
        &before_a,
        inspection_a.probe_rewrite(&golden, PREVIEW_EDIT, &version_b),
    );
    assert_eq!(error.message(), STALE_VERSION);
    assert!(!stage_path(&fixture_a, &golden).exists());
    assert!(!stage_path(&fixture_b, &golden).exists());
    Ok(())
}

#[test]
fn probe_rewrite_rejects_invalid_sequences_without_changes() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let version = preview_version(&inspection, &golden, PREVIEW_EDIT)?;
    let before = tree(&fixture.root);

    let invalid: &[&[u64]] = &[&[], &[0], &[7], &[2, 7]];
    for &selected in invalid {
        let error = assert_refused_unchanged(
            &fixture,
            &before,
            inspection.probe_rewrite(&golden, selected, &version),
        );
        assert_eq!(error.message(), "unknown source sequence");
        assert!(!stage_path(&fixture, &golden).exists());
    }
    let error = assert_refused_unchanged(
        &fixture,
        &before,
        inspection.probe_rewrite(&golden, &[1, 2, 3, 4, 5, 6], &version),
    );
    assert_eq!(error.message(), "selection would orphan tool evidence");
    assert!(!stage_path(&fixture, &golden).exists());
    Ok(())
}

#[test]
fn probe_rewrite_refuses_occupied_stage_without_changes() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let version = preview_version(&inspection, &golden, PREVIEW_EDIT)?;
    let stage = stage_path(&fixture, &golden);
    let v6 = fixture.open_v6()?;
    let sessions = v6.open_existing_child(OsStr::new("sessions"))?;
    let body = sessions.open_existing_child(OsStr::new(&session_hex(&golden)))?;
    publish(&body, "events.new", OCCUPIED_STAGE)?;
    drop(body);
    drop(sessions);
    drop(v6);
    assert_eq!(fs::read(&stage)?, OCCUPIED_STAGE);
    let before = tree(&fixture.root);

    let _ = assert_refused_unchanged(
        &fixture,
        &before,
        inspection.probe_rewrite(&golden, PREVIEW_EDIT, &version),
    );
    assert_eq!(fs::read(&stage)?, OCCUPIED_STAGE);
    assert_eq!(fs::read(fixture.events_path(&golden))?, COMPLETE);
    Ok(())
}

#[test]
fn probe_rewrite_refuses_busy_session_guard_without_changes() -> TestResult {
    let fixture = Fixture::new()?;
    let golden = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let version = preview_version(&inspection, &golden, PREVIEW_EDIT)?;
    let before = tree(&fixture.root);

    let v6 = fixture.open_v6()?;
    let locks = v6.open_existing_child(OsStr::new("locks"))?;
    let lock = format!("{}.lock", session_hex(&golden));
    let guard = locks.try_guard(OsStr::new(&lock), false, false)?;
    let error = storage_error(inspection.probe_rewrite(&golden, PREVIEW_EDIT, &version));
    assert_eq!(error.message(), BUSY);
    assert!(!stage_path(&fixture, &golden).exists());
    assert_eq!(tree(&fixture.root), before);
    drop(guard);
    drop(locks);
    drop(v6);
    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}
