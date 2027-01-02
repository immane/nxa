use super::*;

#[tokio::test]
async fn backend_session_surface_drives_submit_cancel_and_snapshot() {
    let (backend, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    let submit = submit_command(
        front.next_request(),
        front.session.clone(),
        "backend-only task",
        DEMO_PROFILE,
        false,
    )
    .expect("valid submission");
    let reply = backend.handle(submit).await;
    assert!(front.adopt_accepted(&reply));
    let run = reply.run().cloned().expect("accepted run");

    let cancel = backend
        .handle(cancel_command(front.next_request(), &run))
        .await;
    assert_eq!(cancel.reply(), CommandReply::Accepted);

    let (snapshot_reply, snapshot) = backend
        .get_snapshot(GetSnapshotCommand {
            request: front.next_request(),
            run: run.clone(),
        })
        .await;
    assert_eq!(snapshot_reply.reply(), CommandReply::Accepted);
    assert!(snapshot.is_some());
    assert_eq!(snapshot.expect("snapshot exists").run(), &run);
}
#[test]
fn restored_saved_session_continues_into_the_shared_store() {
    let directory = session_store_test_directory();
    let checkpoint = saved_checkpoint("sess-tui-continue");
    let input = "continued from restored TUI";
    // Shut down the runtime and its store workers before opening a second writer.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(continue_saved_session(&directory, &checkpoint, input));

    let reopened = open_saved_store(&directory, &[]);
    let records = reopened
        .load_source_records(checkpoint.session(), 0, 100)
        .expect("source history readable");
    let original = nxa_core::ModelContextItem::user_text("saved conversation").unwrap();
    let continued = nxa_core::ModelContextItem::user_text(input).unwrap();
    assert!(
        records.iter().any(|record| record.item() == &original),
        "saved history was lost: {records:?}"
    );
    assert!(
        records.iter().any(|record| record.item() == &continued),
        "TUI continuation was not persisted: {records:?}"
    );
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}

async fn continue_saved_session(
    directory: &std::path::Path,
    checkpoint: &nxa_core::SessionCheckpoint,
    input: &str,
) {
    let store = open_saved_store(directory, std::slice::from_ref(checkpoint));
    let mut config = defaults_config();
    config.demo = true;
    let template = config.clone();
    let (runtime, streams, _) =
        build_live_runtime_with_store(&config, Some(store.clone())).unwrap();
    let mut sessions = registry();
    sessions.slots[0].backend = BackendSession::from_runtime(runtime);
    sessions.slots[0].streams = streams;
    sessions.slots[0].front =
        Frontend::with_config(SessionId::new("sess-tui-new").unwrap(), config.clone());
    sessions.backend = InProcessBackend::new(template, Some(store));

    execute_session_command(
        &mut sessions,
        &SessionArgs::Restore(checkpoint.session().as_str().to_owned()),
    )
    .await;
    assert_eq!(sessions.active().front.session, *checkpoint.session());
    assert!(transcript(&sessions.active().front).contains("saved conversation"));

    let slot = sessions.active_mut();
    let command = submit_command(
        slot.front.next_request(),
        slot.front.session.clone(),
        input,
        DEMO_PROFILE,
        false,
    )
    .expect("follow-up submit");
    let reply = slot.backend.handle(command).await;
    assert_eq!(reply.reply(), CommandReply::Accepted, "{reply:?}");
    assert!(settle_submit(&mut slot.front, input, &reply, false));
    assert!(
        !reconcile_after_stop(&slot.backend, &mut slot.streams, &mut slot.front, "test").await,
        "follow-up run must reconcile for cleanup"
    );
}

#[test]
fn session_targets_resolve_by_index_label_or_exact_id() {
    let sessions = registry();
    assert_eq!(sessions.resolve_target("1"), Some(0));
    assert_eq!(sessions.resolve_target("s1"), Some(0));
    assert_eq!(sessions.resolve_target("sess-test-1"), Some(0));
    for unknown in ["", "0", "2", "9", "s2", "sess-test-2", "S1", "s 1"] {
        assert_eq!(
            sessions.resolve_target(unknown),
            None,
            "{unknown:?} resolves to nothing, never a guess"
        );
    }
}
#[test]
fn session_switch_moves_only_to_live_slots() {
    let mut sessions = registry();
    assert!(!sessions.switch(0), "the active slot is not re-entered");
    assert!(!sessions.switch(7), "out-of-range indices change nothing");
    assert_eq!(sessions.active, 0);

    let template = defaults_config();
    sessions.slots.push(slot("s2", "sess-test-2", &template));
    assert_eq!(sessions.resolve_target("2"), Some(1));
    assert_eq!(sessions.resolve_target("s2"), Some(1));
    assert!(sessions.switch(1));
    assert_eq!(sessions.active, 1);
    assert!(!sessions.switch(1));
    assert!(sessions.switch(0));
    assert_eq!(sessions.active, 0);
}
#[test]
fn session_create_labels_switches_and_announces() {
    let mut sessions = registry();
    let index = sessions.create().expect("creation succeeds on demo wiring");
    assert_eq!(index, 1);
    assert_eq!(sessions.active, 1);
    assert_eq!(sessions.len(), 2);
    let active = sessions.active();
    assert_eq!(active.label, "s2");
    assert_eq!(active.front.session.as_str(), format!("{DEMO_SESSION}-2"));
    assert_eq!(active.front.state.session_label(), Some("s2"));
    assert!(
        transcript(&active.front).contains("new conversation · s2 · type a task below"),
        "the new slot announces itself in its own history"
    );
}
#[test]
fn session_creation_stops_at_the_live_slot_cap() {
    let mut sessions = registry();
    while sessions.len() < MAX_SESSIONS {
        sessions.create().expect("slots admit up to the cap");
    }
    assert_eq!(sessions.len(), MAX_SESSIONS);
    assert!(!handle_session_command(&mut sessions, &SessionArgs::New));
    assert_eq!(sessions.len(), MAX_SESSIONS, "the cap holds");
    assert!(
        transcript(&sessions.active().front).contains("session limit reached"),
        "the refusal is explicit, never a silent drop"
    );
}
#[test]
fn stdio_restore_adopts_the_child_session_and_reuses_the_decoder() {
    let item = nxa_core::provider::ModelContextItem::user_text("saved conversation")
        .expect("valid restored item");
    let restored = CommandResponse::new(request("req-restore-stdio"), CommandReply::Accepted, None)
        .with_restored_session(session())
        .with_restored_history(vec![item], 2);
    let result = serde_json::json!({
        "session": "sess-child-adopted",
        "restored": nxa_wire::encode_command_response(&restored),
    });

    let (adopted, response) =
        backend::decode_restore_result(&result).expect("the child restore result decodes");
    assert_eq!(adopted.as_str(), "sess-child-adopted");
    assert_eq!(response.reply(), CommandReply::Accepted);
    assert_eq!(
        response.restored_history(),
        restored.restored_history(),
        "the nested response carries the in-process presentation data"
    );
    assert_eq!(response.restored_omitted_items(), 2);

    let mut front = Frontend::with_config(adopted, defaults_config());
    front.state.set_session_label("s2");
    front
        .state
        .record_restored_history(response.restored_history());
    assert!(transcript(&front).contains("saved conversation"));
}
#[test]
fn dropping_an_idle_stdio_slot_sends_session_close() {
    let recorder = Arc::new(Mutex::new(Vec::new()));
    let slot_session = SessionId::new("sess-close").expect("valid session");
    let backend_session =
        backend::StdioSession::for_close_test(slot_session.clone(), Arc::clone(&recorder));
    let (_runtime, streams) = build_runtime().expect("demo wiring builds");
    let front = Frontend::with_config(slot_session.clone(), defaults_config());
    drop(SessionSlot {
        label: "s1".to_owned(),
        backend: BackendSession::Stdio(backend_session),
        streams,
        front,
    });
    assert_eq!(
        recorder.lock().expect("close recorder lockable").as_slice(),
        &[slot_session]
    );
}
#[test]
fn older_stdio_child_without_workspace_keeps_restore_unavailable() {
    let old = nxa_wire::ReadyInfo {
        protocol: 1,
        server: "nxa-headless/0.3.0".to_owned(),
        capabilities: vec!["history".to_owned()],
        limits: nxa_wire::Limits {
            max_frame_bytes: 1_048_576,
            max_pending_requests: 64,
            max_sessions: 8,
        },
        workspace: None,
    };
    assert!(!backend::ready_supports_restore(&old));
    let current = nxa_wire::ReadyInfo {
        workspace: Some(nxa_wire::WorkspaceInfo {
            root: None,
            execution: None,
            report: None,
        }),
        ..old
    };
    assert!(backend::ready_supports_restore(&current));
}
#[test]
fn sessions_serialize_recent_updates_through_the_shared_config_owner() {
    let directory = temp_config_dir("shared-recent");
    let path = directory.join("config.json");
    let config = configured(3, &[], &[]);
    config.user_config.lock().expect("config lockable").path = Some(path.clone());
    let (first_run, mut first) = frontend_with(config.clone());
    let (second_run, mut second) = frontend_with(config);
    first.run_models.insert(first_run.clone(), "m1".to_owned());
    second
        .run_models
        .insert(second_run.clone(), "m2".to_owned());

    // Complete the second slot first, then the first. Each write must
    // include the update already recorded by the other slot.
    assert!(second.apply_events(vec![started(&second_run, 0), finished(&second_run, 1)]));
    assert!(first.apply_events(vec![started(&first_run, 0), finished(&first_run, 1)]));

    let expected = vec!["m1".to_owned(), "m2".to_owned()];
    assert_eq!(first.config_snapshot().recent(), expected);
    let persisted = nxa_config::load(&path)
        .expect("shared config reloads")
        .expect("shared config was saved");
    assert_eq!(persisted.recent(), expected);
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
}
#[test]
fn new_sessions_boot_from_the_latest_shared_recent_model() {
    let template = configured(3, &[], &[]);
    let mut sessions = SessionRegistry::new(slot("s1", "sess-shared-1", &template), template);
    let run = run_id("shared-config-run");
    let first = sessions.active_mut();
    first.front.merger.adopt(&run);
    first.front.run_models.insert(run.clone(), "m2".to_owned());
    assert!(
        first
            .front
            .apply_events(vec![started(&run, 0), finished(&run, 1)])
    );
    assert_eq!(first.front.active_model.as_deref(), Some("m0"));

    sessions.create().expect("new session builds");
    assert_eq!(sessions.active().front.active_model.as_deref(), Some("m2"));
}
#[test]
fn second_accepted_submit_adopts_a_new_run_after_terminal() {
    let first = run_id("run-first");
    let second = run_id("run-second");
    let mut front = Frontend::new(session());
    let accept = |front: &mut Frontend, run: &RunId| {
        let reply = CommandResponse::new(
            front.next_request(),
            CommandReply::Accepted,
            Some(run.clone()),
        );
        assert!(front.adopt_accepted(&reply), "accepted submits adopt");
    };
    // Drive events through the merger exactly like the loop does, so
    // finalization, sequencing, and focus behave identically.
    let apply = |front: &mut Frontend, events: Vec<RunEvent>| {
        for event in events {
            let pushed = front.merger.push(event);
            front.apply_events(pushed);
        }
    };
    accept(&mut front, &first);
    apply(&mut front, vec![started(&first, 0), finished(&first, 1)]);
    assert!(front.merger.is_finalized(), "the first run finalized");
    assert_eq!(
        front.focus,
        Focus::Composer,
        "focus returns for the next task"
    );
    accept(&mut front, &second);
    assert!(
        !front.merger.is_finalized(),
        "the second accepted run reopens the merger"
    );
    apply(&mut front, vec![started(&second, 0), finished(&second, 1)]);
    assert_eq!(front.state.last_seq(), Some(1), "per-run sequences restart");
    assert!(
        front.state.is_finished(),
        "the second outcome was presented"
    );
}
#[test]
fn follow_up_events_wait_for_accepted_adoption_and_stale_runs_are_rejected() {
    let first = run_id("run-first-follow-up");
    let second = run_id("run-second-follow-up");
    let mut front = Frontend::new(session());
    let apply = |front: &mut Frontend, events: Vec<RunEvent>| {
        for event in events {
            let pushed = front.merger.push(event);
            front.apply_events(pushed);
        }
    };
    let accepted = |front: &mut Frontend, run: &RunId| {
        let reply = CommandResponse::new(
            front.next_request(),
            CommandReply::Accepted,
            Some(run.clone()),
        );
        assert!(settle_submit(front, "turn", &reply, false));
    };
    accepted(&mut front, &first);
    apply(&mut front, vec![started(&first, 0), finished(&first, 1)]);
    assert!(front.merger.is_finalized());

    // A follow-up turn's events cannot merge before its accepted reply.
    assert!(front.merger.push(started(&second, 0)).is_empty());
    assert!(front.merger.is_finalized());
    assert_eq!(front.merger.active_run(), Some(&first));
    assert_eq!(front.state.last_seq(), Some(1));
    let rejected = front.merger.rejected();

    // Busy and rejected replies adopt nothing, so the events stay rejected.
    for reply in [CommandReply::Busy, CommandReply::Rejected] {
        let response = CommandResponse::new(front.next_request(), reply, Some(second.clone()));
        assert!(!settle_submit(&mut front, "turn", &response, false));
        assert_eq!(front.merger.active_run(), Some(&first));
        assert!(front.merger.push(started(&second, 0)).is_empty());
    }
    assert_eq!(front.merger.rejected(), rejected + 2);

    // Only the accepted reply adopts the new run; buffered events then merge.
    accepted(&mut front, &second);
    assert_eq!(front.merger.active_run(), Some(&second));
    assert!(!front.merger.is_finalized());
    apply(&mut front, vec![started(&second, 0), finished(&second, 1)]);
    assert!(front.merger.is_finalized());
    assert_eq!(front.state.last_seq(), Some(1));

    // The previous run is stale and cannot merge into the new turn.
    assert!(front.merger.push(text(&first, 2, "stale")).is_empty());
    assert_eq!(front.merger.rejected(), rejected + 3);
}
#[tokio::test]
async fn rejected_steer_preserves_draft_and_adopts_nothing() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-active-duplicate");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    front.apply_events(vec![started(&run, 0)]);
    front.state.composer_type('h');
    front.state.composer_type('i');
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(front.state.composer(), "hi");
    assert_eq!(front.request_counter, 1, "one steer attempt");
    assert_eq!(front.state.queued_prompts, 0);
    assert_eq!(front.merger.active_run(), Some(&run));
    assert_eq!(user_line_count(&front), 0);
    assert!(
        transcript(&front).contains("the run no longer accepts steering"),
        "the stale target is reported without submitting another run"
    );
}
