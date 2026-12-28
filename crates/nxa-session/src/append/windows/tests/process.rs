use super::*;

const SECOND: &str = "second-id";
const MODE: &str = "lease";
const BUSY: &str = "session is in use by another writer";
const TEST_NAME: &str =
    "append::host::tests::process::exclusive_child_lease_blocks_a_and_releases_on_termination";
const TINY_A: &[u8] = br#"{"kind":"source_batch","record":[{"session":"golden-session","sequence":7,"run":"run-golden","item":{"kind":"user_text","text":"Tiny process prompt"}}]}
"#;
const TINY_B: &[u8] = br#"{"kind":"source_batch","record":[{"session":"second-id","sequence":7,"run":"run-golden","item":{"kind":"user_text","text":"Tiny process prompt"}}]}
"#;

fn second_id() -> SessionId {
    SessionId::new(SECOND).expect("second session ID")
}

#[test]
fn exclusive_child_lease_blocks_a_and_releases_on_termination() -> TestResult {
    if let Some((fixture, mode)) = super::child::fixture()? {
        if mode != MODE {
            return Err(io::Error::other(format!("unexpected process child mode {mode:?}")).into());
        }
        let inspection = fixture.inspect(KEY_A);
        inspection.with_body(&golden_id(), true, |_, _| {
            super::child::ready().map_err(crate::append::io_error)
        })?;
        return Ok(());
    }

    let second_log = std::str::from_utf8(COMPLETE)?.replace(GOLDEN, SECOND);
    let fixture = Fixture::with_sessions(&[
        (GOLDEN, COMPLETE, 2, Some(TITLE)),
        (SECOND, second_log.as_bytes(), 2, Some(TITLE)),
    ])?;
    let golden = golden_id();
    let second = second_id();
    let expected_a = [COMPLETE, TINY_A].concat();
    let expected_b = [second_log.as_bytes(), TINY_B].concat();

    super::child::run(&fixture, TEST_NAME, MODE, || {
        let inspection = fixture.inspect(KEY_A);
        let listed = inspection.list_page(None, 10)?;
        let names: Vec<_> = listed
            .sessions
            .iter()
            .map(|entry| entry.session.as_str())
            .collect();
        assert_eq!(names, vec![GOLDEN, SECOND]);
        assert_storage_error(inspection.records(&golden, 0, 10), BUSY);
        assert_storage_error(inspection.probe_append(&golden, TINY_A), BUSY);
        assert_eq!(fs::read(fixture.events_path(&golden))?, COMPLETE);
        let records = inspection.records(&second, 0, 10)?;
        assert_eq!(
            records["records"].as_array().expect("second records").len(),
            6
        );
        assert!(inspection.probe_append(&second, TINY_B)?);
        assert_eq!(fs::read(fixture.events_path(&second))?, expected_b);
        Ok(())
    })?;

    let inspection = fixture.inspect(KEY_A);
    assert!(inspection.probe_append(&golden, TINY_A)?);
    assert!(!inspection.probe_append(&golden, TINY_A)?);
    assert_eq!(fs::read(fixture.events_path(&golden))?, expected_a);
    drop(inspection);

    for _ in 0..2 {
        let inspection = fixture.inspect(KEY_A);
        for (id, expected) in [
            (&golden, expected_a.as_slice()),
            (&second, expected_b.as_slice()),
        ] {
            let records = inspection.records(id, 0, 10)?;
            let rows = records["records"].as_array().expect("reopened records");
            assert_eq!(rows.len(), 7);
            assert_eq!(rows[6]["sequence"].as_u64(), Some(7));
            assert_eq!(rows[6]["preview"].as_str(), Some("Tiny process prompt"));
            assert_eq!(fs::read(fixture.events_path(id))?.as_slice(), expected);
        }
    }
    Ok(())
}
