use super::*;

const PARTIAL: &str = "partial";
const FULL: &str = "full";
const BUSY_REFUSAL: &str = "session is in use by another writer";
const PARTIAL_TEST: &str =
    "append::host::tests::interruption::killed_partial_append_restores_prefix_and_applies_once";
const FULL_TEST: &str =
    "append::host::tests::interruption::killed_complete_append_before_receipt_retries_once";

fn run_child(fixture: &Fixture, mode: &str) -> TestResult {
    let addition = match mode {
        PARTIAL => &NEXT_BATCH[..NEXT_BATCH.len() - 1],
        FULL => NEXT_BATCH,
        _ => {
            return Err(
                io::Error::other(format!("invalid interruption child mode: {mode}")).into(),
            );
        }
    };
    let id = golden_id();
    let v6 = PrivateDirectory::open_existing(&fixture.root, OsStr::new("v6"))?;
    let inspection = super::super::inspect_fixture(v6, KEY_A);
    inspection.with_body(&id, true, |directory, _entry| {
        let name = OsStr::new("events.jsonl");
        let stream = directory
            .open_stream(name)
            .map_err(crate::append::io_error)?;
        let stamp = stream.stamp().map_err(crate::append::io_error)?;
        if stamp.size() != COMPLETE.len() as u64 {
            return Err(crate::append::invalid());
        }
        let end = stamp.size();
        drop(stream);
        let mut update = directory
            .open_update(name, stamp)
            .map_err(crate::append::io_error)?;
        update
            .append(end, addition)
            .map_err(crate::append::io_error)?;
        drop(update);
        super::child::ready().map_err(crate::append::io_error)?;
        Ok(())
    })?;
    Ok(())
}

fn exercise(test_name: &str, mode: &str) -> TestResult {
    if let Some((fixture, child_mode)) = super::child::fixture()? {
        if child_mode.as_str() != mode {
            return Err(io::Error::other(format!(
                "unexpected interruption child mode {child_mode:?}"
            ))
            .into());
        }
        return run_child(&fixture, mode);
    }

    let fixture = Fixture::new()?;
    let id = golden_id();
    let baseline = fixture.inspect(KEY_A).records(&id, 0, 10)?;
    let baseline_rows = baseline["records"]
        .as_array()
        .expect("baseline records")
        .clone();

    super::child::run(&fixture, test_name, mode, || {
        let before = fs::read(fixture.events_path(&id))?;
        let inspection = fixture.inspect(KEY_A);
        assert_storage_error(inspection.probe_append(&id, NEXT_BATCH), BUSY_REFUSAL);
        assert_eq!(fs::read(fixture.events_path(&id))?, before);
        Ok(())
    })?;

    let partial = &NEXT_BATCH[..NEXT_BATCH.len() - 1];
    let before_retry = if mode == PARTIAL {
        [COMPLETE, partial].concat()
    } else {
        [COMPLETE, NEXT_BATCH].concat()
    };
    assert_eq!(fs::read(fixture.events_path(&id))?, before_retry);

    let inspection = fixture.inspect(KEY_A);
    let committed = inspection.records(&id, 0, 10)?;
    let committed_rows = committed["records"].as_array().expect("committed records");
    assert_eq!(committed_rows.len(), if mode == PARTIAL { 6 } else { 7 });
    assert_eq!(&committed_rows[..6], baseline_rows.as_slice());

    let appended = inspection.probe_append(&id, NEXT_BATCH)?;
    assert_eq!(appended, mode == PARTIAL);
    let expected = [COMPLETE, NEXT_BATCH].concat();
    assert_eq!(fs::read(fixture.events_path(&id))?, expected);
    assert!(!inspection.probe_append(&id, NEXT_BATCH)?);
    assert_eq!(fs::read(fixture.events_path(&id))?, expected);

    let records = inspection.records(&id, 0, 10)?;
    let rows = records["records"].as_array().expect("records");
    assert_eq!(rows.len(), 7);
    assert_eq!(&rows[..6], baseline_rows.as_slice());
    assert_eq!(rows[6]["sequence"].as_u64(), Some(7));
    let version = records["version"].as_str().expect("version").to_owned();
    drop(inspection);

    for _ in 0..2 {
        let reopened = fixture.inspect(KEY_A);
        let records = reopened.records(&id, 0, 10)?;
        let rows = records["records"].as_array().expect("reopened records");
        assert_eq!(rows.len(), 7);
        assert_eq!(&rows[..6], baseline_rows.as_slice());
        assert_eq!(rows[6]["sequence"].as_u64(), Some(7));
        assert_eq!(records["version"].as_str(), Some(version.as_str()));
        assert_eq!(fs::read(fixture.events_path(&id))?, expected);
    }
    Ok(())
}

#[test]
fn killed_partial_append_restores_prefix_and_applies_once() -> TestResult {
    exercise(PARTIAL_TEST, PARTIAL)
}

#[test]
fn killed_complete_append_before_receipt_retries_once() -> TestResult {
    exercise(FULL_TEST, FULL)
}
