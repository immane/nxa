use super::*;

#[test]
fn terminal_outcome_records_the_model_bound_to_the_run_and_saves_the_document() {
    let directory = temp_config_dir("terminal-save");
    let path = directory.join("config.json");
    let config = configured(3, &[], &[]);
    config.user_config.lock().expect("config lockable").path = Some(path.clone());
    let (run, mut front) = frontend_with(config);
    front.run_models.insert(run.clone(), "m1".to_owned());
    front.active_model = Some("m2".to_owned());

    assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
    assert_eq!(
        front.config_snapshot().recent().first().map(String::as_str),
        Some("m1"),
        "later picker changes do not alter run attribution"
    );
    let persisted = nxa_config::load(&path)
        .expect("the document is readable")
        .expect("it exists");
    assert_eq!(
        persisted.recent().first().map(String::as_str),
        Some("m1"),
        "the usage was written back to the file the session loaded"
    );
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
}
#[test]
fn dropping_a_slot_with_an_unfinished_run_leaves_close_to_eof() {
    let recorder = Arc::new(Mutex::new(Vec::new()));
    let slot_session = SessionId::new("sess-close-live").expect("valid session");
    let backend_session =
        backend::StdioSession::for_close_test(slot_session.clone(), Arc::clone(&recorder));
    let (_runtime, streams) = build_runtime().expect("demo wiring builds");
    let mut front = Frontend::with_config(slot_session, defaults_config());
    front.merger.adopt(&run_id("run-unfinished"));
    drop(SessionSlot {
        label: "s1".to_owned(),
        backend: BackendSession::Stdio(backend_session),
        streams,
        front,
    });
    assert!(
        recorder.lock().expect("close recorder lockable").is_empty(),
        "an active run is left to the child's EOF handling"
    );
}
#[tokio::test]
async fn absorb_drains_the_control_channel_behind_a_buffered_outcome() {
    let run = run_id("run-drain-control");
    let (data_tx, data_rx) = mpsc::channel(8);
    let (control_tx, control_rx) = mpsc::channel(8);
    let mut streams = EventStreams {
        data: data_rx,
        control: control_rx,
    };
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    data_tx.try_send(started(&run, 0)).expect("capacity");
    control_tx
        .try_send(text(&run, 1, "alpha"))
        .expect("capacity");

    // The outcome is observed while both channels still hold earlier
    // traffic, so the control side must be drained too.
    assert!(absorb(&mut front, finished(&run, 2), &mut streams));
    assert!(front.merger.is_finalized());
    assert!(!front.merger.has_pending());
    assert_eq!(front.merger.gaps(), 0, "every sequence arrived");
    assert_eq!(front.state.last_seq(), Some(2));

    let transcript = transcript(&front);
    let at = |needle: &str| {
        transcript
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} is presented"))
    };
    assert!(at("alpha") < at("finished: Completed"));
}
#[tokio::test]
async fn reconcile_absorbs_a_queued_event_then_times_out_on_open_channel() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (run, mut front) = adopted_orphan();
    let (data_tx, data_rx) = mpsc::channel(4);
    let (control_tx, control_rx) = mpsc::channel(4);
    let mut streams = EventStreams {
        data: data_rx,
        control: control_rx,
    };
    data_tx.try_send(text(&run, 0, "queued")).expect("capacity");
    drop(data_tx);
    let _control_still_open = control_tx;

    assert!(
        reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await,
        "no terminal outcome arrives, so unresolved work is reported"
    );
    assert!(!front.merger.is_finalized());
    let transcript = transcript(&front);
    assert!(
        transcript.contains("quit: cancel reply"),
        "the attempted cancellation is recorded"
    );
}
