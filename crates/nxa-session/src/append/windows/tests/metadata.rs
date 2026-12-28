use super::*;

const A: &str = "a";
const B: &str = "b";
const INVALID_LOG: &str = "invalid session log or index";
const INVALID_FIELDS: &str = "session store fields are invalid";
const PENDING_REFUSAL: &str = "session publication requires recovery; reopen the store";
const CURSOR_REFUSAL: &str = "session listing changed; refresh the cursor";

fn spec(name: &str) -> SessionSpec<'_> {
    (name, COMPLETE, 2, Some(TITLE))
}

fn replace(directory: &PrivateDirectory, name: &str, bytes: &[u8]) -> io::Result<()> {
    let stamp = directory.open_stream(OsStr::new(name))?.stamp()?;
    let backup = format!("{name}.old");
    directory.move_existing_new(OsStr::new(name), stamp, OsStr::new(&backup))?;
    publish(directory, name, bytes)
}

fn with_metadata(index: &[u8], bindings: &[u8]) -> io::Result<Fixture> {
    let fixture = Fixture::with_sessions(&[spec(A), spec(B)])?;
    let v6 = fixture.open_v6()?;
    replace(&v6, "session-index.json", index)?;
    replace(&v6, "session-projects.json", bindings)?;
    Ok(fixture)
}

fn generation_index(epoch: u64, generation: u64) -> Vec<u8> {
    format!(
        "[{{\"revision\":6,\"epoch\":{epoch}}}\n,{}\n]\n",
        json!({
            "session": A,
            "generation": generation,
            "logical_revision": 2,
            "title": TITLE,
        })
    )
    .into_bytes()
}

#[test]
fn malformed_and_stale_metadata_pairs_are_refused_without_mutation() -> TestResult {
    let duplicate = [spec(A), spec(A)];
    let reversed = [spec(B), spec(A)];
    let extra = [spec(A), spec(B)];
    let mut truncated_index = index_bytes(1, &[spec(A), spec(B)]);
    truncated_index.truncate(truncated_index.len() - 2);
    let mut truncated_bindings = bindings_bytes(&[spec(A), spec(B)], "default");
    truncated_bindings.truncate(truncated_bindings.len() - 2);
    let cases = [
        (
            "duplicate rows",
            index_bytes(1, &duplicate),
            bindings_bytes(&duplicate, "default"),
            INVALID_LOG,
        ),
        (
            "out of order rows",
            index_bytes(1, &reversed),
            bindings_bytes(&reversed, "default"),
            INVALID_LOG,
        ),
        (
            "missing binding",
            index_bytes(1, &[spec(A)]),
            bindings_bytes(&[], "default"),
            INVALID_LOG,
        ),
        (
            "extra binding",
            index_bytes(1, &[spec(A)]),
            bindings_bytes(&extra, "default"),
            INVALID_LOG,
        ),
        (
            "generation zero",
            generation_index(1, 0),
            bindings_bytes(&[spec(A)], "default"),
            INVALID_LOG,
        ),
        (
            "generation beyond epoch",
            generation_index(1, 2),
            bindings_bytes(&[spec(A)], "default"),
            INVALID_LOG,
        ),
        (
            "truncated index EOF",
            truncated_index,
            bindings_bytes(&[spec(A), spec(B)], "default"),
            INVALID_LOG,
        ),
        (
            "truncated binding EOF",
            index_bytes(1, &[spec(A), spec(B)]),
            truncated_bindings,
            INVALID_LOG,
        ),
        (
            "mismatched binding key",
            index_bytes(1, &[spec(A)]),
            bindings_bytes(&[spec(B)], "default"),
            INVALID_FIELDS,
        ),
    ];
    for (name, index, bindings, expected) in cases {
        let fixture = with_metadata(&index, &bindings)?;
        let before = tree(&fixture.root);
        let inspection = fixture.inspect(KEY_A);
        let error = storage_error(inspection.list_page(None, 10));
        assert_eq!(error.message(), expected, "{name}");
        drop(inspection);
        assert_eq!(tree(&fixture.root), before, "{name}");
    }
    Ok(())
}

#[test]
fn later_binding_mismatch_blocks_mutation_of_a_valid_first_row() -> TestResult {
    let fixture = Fixture::new()?;
    let id = golden_id();
    let inspection = fixture.inspect(KEY_A);
    let version = inspection.records(&id, 0, 1)?["version"]
        .as_str()
        .unwrap()
        .to_owned();
    replace(
        &fixture.open_v6()?,
        "session-projects.json",
        &bindings_bytes(&[spec(GOLDEN), spec("wrong-id")], "default"),
    )?;
    let before = tree(&fixture.root);
    storage_error(inspection.probe_append(&id, NEXT_BATCH));
    storage_error(inspection.probe_rewrite(&id, PREVIEW_EDIT, &version));
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn metadata_corruption_past_first_page_is_read_lazily_without_mutation() -> TestResult {
    let mut index = index_bytes(1, &[spec(A), spec(B)]);
    assert!(index.ends_with(b"]\n"));
    index.truncate(index.len() - 2);
    index.extend_from_slice(b",{\"session\":\"c\"\n]\n");
    let bindings = bindings_bytes(&[spec(A), spec(B), spec("c")], "default");
    let fixture = with_metadata(&index, &bindings)?;
    let before = tree(&fixture.root);
    let inspection = fixture.inspect(KEY_A);

    let first = inspection.list_page(None, 1)?;
    assert_eq!(first.sessions.len(), 1);
    assert_eq!(first.sessions[0].session.as_str(), A);
    assert_eq!(first.sessions[0].logical_revision, 2);
    assert_eq!(first.projects, vec!["default".to_owned()]);
    assert_eq!(
        first
            .titles
            .get(&SessionId::new(A).expect("session ID"))
            .map(String::as_str),
        Some(TITLE)
    );
    let cursor = first.next.expect("first page has a continuation");
    assert_eq!(cursor.epoch, 1);

    assert_storage_error(inspection.list_page(Some(&cursor), 1), INVALID_LOG);
    assert_storage_error(inspection.list_page(None, 2), INVALID_LOG);
    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn stale_cursor_epoch_is_refused_after_valid_metadata_replacement() -> TestResult {
    let fixture = Fixture::new()?;
    let inspection = fixture.inspect(KEY_A);
    let first = inspection.list_page(None, 1)?;
    assert_eq!(first.sessions.len(), 1);
    assert_eq!(first.sessions[0].session.as_str(), GOLDEN);
    let stale = first.next.expect("first page has a continuation");
    assert_eq!(stale.epoch, 1);

    let updated = [
        (GOLDEN, COMPLETE, 3, Some(TITLE)),
        (CORRUPT, MALFORMED_COMPLETE_LINE, 4, None),
    ];
    let v6 = fixture.open_v6()?;
    replace(&v6, "session-index.json", &index_bytes(2, &updated))?;
    replace(
        &v6,
        "session-projects.json",
        &bindings_bytes(&updated, "default"),
    )?;
    drop(v6);
    let before = tree(&fixture.root);

    assert_storage_error(inspection.list_page(Some(&stale), 10), CURSOR_REFUSAL);
    let refreshed = inspection.list_page(None, 10)?;
    assert_eq!(refreshed.sessions.len(), 2);
    assert_eq!(refreshed.sessions[0].session.as_str(), GOLDEN);
    assert_eq!(refreshed.sessions[0].logical_revision, 3);
    assert_eq!(refreshed.sessions[1].session.as_str(), CORRUPT);
    assert_eq!(refreshed.sessions[1].logical_revision, 4);
    assert_eq!(
        refreshed.projects,
        vec!["default".to_owned(), "default".to_owned()]
    );
    assert_eq!(
        refreshed.titles.get(&golden_id()).map(String::as_str),
        Some(TITLE)
    );
    assert!(refreshed.next.is_none());

    let page = inspection.list_page(None, 1)?;
    let fresh = page.next.expect("replacement metadata has a continuation");
    assert_eq!(fresh.epoch, 2);
    let rest = inspection.list_page(Some(&fresh), 10)?;
    assert_eq!(rest.sessions.len(), 1);
    assert_eq!(rest.sessions[0].session.as_str(), CORRUPT);
    assert_eq!(rest.sessions[0].logical_revision, 4);
    assert!(rest.next.is_none());

    drop(inspection);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}

#[test]
fn pending_marker_refuses_mixed_metadata_without_recovery_or_mutation() -> TestResult {
    let fixture = Fixture::new()?;
    let inspection = fixture.inspect(KEY_A);
    let first = inspection.list_page(None, 1)?;
    let stale = first.next.expect("first page has a continuation");
    assert_eq!(stale.epoch, 1);

    let mixed_index = [(GOLDEN, COMPLETE, 3, Some(TITLE))];
    let old_bindings = [
        (GOLDEN, COMPLETE, 2, Some(TITLE)),
        (CORRUPT, MALFORMED_COMPLETE_LINE, 2, Some(TITLE)),
    ];
    let pending = br#"{"epoch":1,"before":null,"after":null,"offset":0}"#;
    let v6 = fixture.open_v6()?;
    replace(&v6, "session-index.json", &index_bytes(2, &mixed_index))?;
    replace(
        &v6,
        "session-projects.json",
        &bindings_bytes(&old_bindings, "default"),
    )?;
    publish(&v6, "session-pending.json", pending)?;
    drop(v6);
    let before = tree(&fixture.root);

    assert_storage_error(inspection.list_page(None, 10), PENDING_REFUSAL);
    assert_storage_error(inspection.list_page(Some(&stale), 10), PENDING_REFUSAL);
    drop(inspection);
    assert_eq!(tree(&fixture.root), before);

    let reopened = fixture.inspect(KEY_A);
    assert_storage_error(reopened.list_page(None, 10), PENDING_REFUSAL);
    drop(reopened);
    assert_eq!(tree(&fixture.root), before);
    Ok(())
}
