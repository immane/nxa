use super::*;

#[cfg(feature = "container")]
#[tokio::test]
async fn container_startup_uses_normal_keys_but_cannot_submit() {
    let mut front = Frontend::new(session());
    front.execution = ExecutionMode::Container;
    for code in [KeyCode::Char('q'), KeyCode::Char('u'), KeyCode::Enter] {
        assert!(
            !handle_key_with_runtime(&mut front, None, KeyEvent::new(code, KeyModifiers::NONE))
                .await
        );
    }
    assert_eq!(front.state.composer(), "qu");
    assert_eq!(front.request_counter, 0);
    assert!(front.state.active_run().is_none());
    assert!(front.selection.is_none());
    assert!(front.state.transcript().is_empty());

    assert!(
        !handle_key_with_runtime(
            &mut front,
            None,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)
        )
        .await
    );
    assert_eq!(front.state.composer(), "qu\n");
    assert!(
        !handle_key_with_runtime(
            &mut front,
            None,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
        )
        .await
    );
    assert_eq!(front.focus, Focus::Viewport);
    for code in [
        KeyCode::Char(':'),
        KeyCode::Char('h'),
        KeyCode::Char('e'),
        KeyCode::Char('l'),
        KeyCode::Char('p'),
        KeyCode::Enter,
    ] {
        assert!(
            !handle_key_with_runtime(&mut front, None, KeyEvent::new(code, KeyModifiers::NONE))
                .await
        );
    }
    assert!(front.state.help_open());
    assert_eq!(front.state.composer(), "qu\n");
}
#[test]
fn free_rate_limit_switches_only_the_next_selection_without_recording_use() {
    let (run, mut front) = frontend_with(defaults_config());
    let model = "free/Kilo/kilo-auto/free".to_owned();
    front.active_model = Some(model.clone());
    front.run_models.insert(run.clone(), model);
    front.free_alternatives.push("free/Vireonix/auto".into());
    let error = nxa_core::AgentError::new(
        nxa_core::ErrorCategory::RateLimited,
        "provider rate limit reached",
        nxa_core::RetryGuidance::RetryAfterBackoff,
    )
    .unwrap();
    let failed = RunEvent::new(
        session(),
        run.clone(),
        1,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Failed, PersistenceState::Ephemeral, None)
                .unwrap()
                .with_error(error),
        ),
    );
    assert!(front.apply_events([started(&run, 0), failed]));
    assert_eq!(front.active_model.as_deref(), Some("free/Vireonix/auto"));
    assert!(front.config_snapshot().recent().is_empty());
    assert!(front.run_models.is_empty());
}
#[tokio::test]
async fn session_picker_shortcut_filters_and_switches_without_losing_drafts() {
    let mut sessions = registry();
    sessions.active_mut().front.state.composer_type('a');
    let index = sessions.create().unwrap();
    sessions.switch(index);
    sessions.active_mut().front.state.composer_type('b');
    let key = KeyEvent::new(
        crossterm::event::KeyCode::Char('s'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    let slot = sessions.active_mut();
    assert!(!handle_key_with_runtime(&mut slot.front, Some(&slot.backend), key).await);
    assert_eq!(
        slot.front.pending_session_cmds.pop(),
        Some(SessionArgs::Pick)
    );
    execute_session_command(&mut sessions, &SessionArgs::Pick).await;
    let front = &mut sessions.active_mut().front;
    assert!(front.state.session_picker_open());
    assert_eq!(front.state.session_choices().len(), 2);
    front.state.picker_push('1');
    assert_eq!(front.state.picker_matches(), vec![0]);
    handle_overlay_key(
        front,
        KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ),
    );
    let command = front.pending_session_cmds.pop().unwrap();
    assert_eq!(command, SessionArgs::Switch("sess-test-1".to_owned()));
    execute_session_command(&mut sessions, &command).await;
    assert_eq!(sessions.active, 0);
    assert_eq!(sessions.active().front.state.composer(), "a");
    assert_eq!(sessions.slots[1].front.state.composer(), "b");
}
#[tokio::test]
async fn session_picker_restores_saved_history_and_deduplicates_live_sessions() {
    let directory = session_store_test_directory();
    let checkpoint = saved_checkpoint("sess-saved-picker");
    let store = open_saved_store(&directory, std::slice::from_ref(&checkpoint));
    let mut sessions = registry();
    let (runtime, streams, _) =
        build_live_runtime_with_store(sessions.backend.template(), Some(store.clone())).unwrap();
    sessions.slots[0].backend = BackendSession::from_runtime(runtime);
    sessions.slots[0].streams = streams;
    install_store(&mut sessions, store);
    execute_session_command(&mut sessions, &SessionArgs::Pick).await;
    let front = &mut sessions.active_mut().front;
    assert_eq!(front.state.session_choices().len(), 2);
    assert_eq!(front.state.session_choices()[1].label, "saved conversation");
    for character in "saved-picker".chars() {
        front.state.picker_push(character);
    }
    handle_overlay_key(
        front,
        KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ),
    );
    let command = front.pending_session_cmds.pop().unwrap();
    assert_eq!(
        command,
        SessionArgs::Restore("sess-saved-picker".to_owned())
    );
    execute_session_command(&mut sessions, &command).await;
    assert_eq!(
        sessions.active().front.session,
        *checkpoint.session(),
        "{}",
        transcript(&sessions.active().front)
    );
    assert!(transcript(&sessions.active().front).contains("saved conversation"));
    execute_session_command(&mut sessions, &SessionArgs::Pick).await;
    let choices = sessions.active().front.state.session_choices();
    assert_eq!(choices.len(), 2);
    assert!(choices.iter().all(|choice| !choice.saved));
    drop(sessions);
    std::fs::remove_dir_all(directory).unwrap();
}
#[tokio::test]
async fn blocked_maintenance_keeps_input_responsive_and_reports_errors_to_origin() {
    for command in [SessionArgs::Delete("sess-old".to_owned())] {
        let mut sessions = registry();
        let (started, receiver) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        install_store(
            &mut sessions,
            SessionStoreHandle::new(Box::new(BlockedMaintenanceStore {
                started: Some(started),
                release: blocked,
            })),
        );
        tokio::time::timeout(
            Duration::from_secs(1),
            execute_session_command(&mut sessions, &command),
        )
        .await
        .expect("command must return before disk finishes");
        tokio::time::timeout(Duration::from_secs(1), receiver)
            .await
            .unwrap()
            .unwrap();
        assert!(!sessions.poll_maintenance(), "worker remains blocked");
        for duplicate in [
            command.clone(),
            SessionArgs::List,
            SessionArgs::Restore("sess-old".into()),
        ] {
            tokio::time::timeout(
                Duration::from_secs(1),
                execute_session_command(&mut sessions, &duplicate),
            )
            .await
            .expect("no command waits behind the store lock");
        }
        assert!(
            transcript(&sessions.active().front)
                .contains("no additional storage command was started")
        );

        // Input still reaches the real key-batch handler while the store
        // worker is blocked, including the normal desktop quit sequence.
        let current = sessions.active_mut();
        current.front.storage_busy = true;
        current.front.focus = Focus::Composer;
        current.front.state.composer_type('x');
        assert!(!handle_key(&mut current.front, &current.backend, press(KeyCode::Enter)).await);
        assert_eq!(current.front.state.composer(), "x");
        assert!(transcript(&current.front).contains("draft preserved"));
        current.front.focus = Focus::Viewport;
        let mut keys = [
            press(KeyCode::Char(':')),
            press(KeyCode::Char('q')),
            press(KeyCode::Enter),
        ]
        .into_iter();
        let batch = tokio::time::timeout(
            Duration::from_secs(1),
            handle_key_batch(
                &mut current.front,
                &current.backend,
                || Ok(keys.next().map(Input::Key)),
                MAX_KEYS_PER_TICK,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(batch.quit);
        assert!(
            sessions.maintenance.is_some(),
            "quit does not imply rollback"
        );

        let second = slot("s2", "sess-test-2", sessions.backend.template());
        sessions.slots.push(second);
        sessions.active = 1;
        release.send(()).unwrap();
        finish_maintenance(&mut sessions).await;
        assert!(!transcript(&sessions.active().front).contains("injected publication"));
        let notices = transcript(&sessions.slots[0].front);
        assert!(notices.contains("injected publication is uncertain; reopen required"));
        assert!(notices.contains("restart the TUI to reconcile storage before retrying"));
        assert!(!notices.contains("deleted saved session sess-old"));
    }
}
#[test]
fn viewport_m_cycles_admission_order_and_reports_the_selection() {
    let (run, mut front) = frontend_with(configured(3, &[], &[]));
    front.focus = Focus::Viewport;
    assert_eq!(front.active_model.as_deref(), Some("m0"));

    front.cycle_model();
    assert_eq!(front.active_model.as_deref(), Some("m1"));
    assert!(transcript(&front).contains("model: m1"));

    front.cycle_model();
    front.cycle_model();
    assert_eq!(
        front.active_model.as_deref(),
        Some("m0"),
        "cycling wraps at the end of the admission order"
    );
    assert!(
        !front.state.is_finished(),
        "cycling is presentation only: {run} is untouched"
    );
}
#[test]
fn model_display_follows_selection_and_clears_on_dangle() {
    let (_run, mut front) = frontend_with(configured(2, &[], &[]));
    assert_eq!(front.state.active_model(), Some("m0"));
    assert_eq!(front.state.active_provider(), Some("demo-provider"));
    front.focus = Focus::Viewport;
    front.cycle_model();
    assert_eq!(front.state.active_model(), Some("m1"));
    assert_eq!(front.state.active_provider(), Some("demo-provider"));
    // A selection that no longer resolves clears the display instead
    // of showing a stale name.
    front.active_model = Some("ghost".to_owned());
    front.sync_model_display();
    assert_eq!(front.state.active_model(), None);
    assert_eq!(front.state.active_provider(), None);
}
#[test]
fn stdio_submit_carries_the_frozen_model_and_a_picker_change_affects_later_runs() {
    let mut front = Frontend::with_config(session(), configured(2, &[], &[]));
    let binding = Arc::new(Mutex::new(LiveSelection {
        config: front.config_snapshot(),
        config_path: None,
        provider_settings: Default::default(),
        active_model: Some("m0".to_owned()),
        demo: false,
        pending_run: None,
        pending_run_id: None,
    }));
    front.attach_live(
        RunSelection::from_handle(binding),
        None,
        ExecutionMode::Local,
    );

    assert!(front.prepare_run_selection());
    let selection = front
        .selection
        .as_ref()
        .expect("selection is attached")
        .clone();
    assert_eq!(
        frozen_submit_model(&selection, true).as_deref(),
        Some("m0"),
        "the stdio submit sends the selection frozen before dispatch"
    );
    front.select_model("m1");
    assert_eq!(
        frozen_submit_model(&selection, true).as_deref(),
        Some("m0"),
        "a picker change before acceptance does not rewrite the frozen model"
    );
    front.clear_unaccepted_selection(true);
    assert!(front.prepare_run_selection());
    assert_eq!(
        frozen_submit_model(&selection, true).as_deref(),
        Some("m1"),
        "the next run freezes the newly selected model"
    );
    assert_eq!(
        frozen_submit_model(&selection, false),
        None,
        "an older child receives no per-run field"
    );
}
#[test]
fn stdio_config_snapshot_builds_picker_favourites_recents_and_modes() {
    let mut front = Frontend::with_config(session(), defaults_config());
    front.use_config_snapshot(test_config_snapshot(), true);

    let config = front.config_snapshot();
    assert_eq!(
        config
            .models()
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["m0", "m1", "m2"]
    );
    assert_eq!(config.favourites(), ["m0".to_owned()]);
    assert_eq!(
        config.recent(),
        ["m2".to_owned(), "m1".to_owned()],
        "recents keep the snapshot's most-recent-first order"
    );
    assert_eq!(config.modes().len(), 1);
    assert_eq!(config.default_mode(), Some("review"));
    assert!(front.state.reasoning_visible());
    assert_eq!(
        front.active_model.as_deref(),
        Some("m2"),
        "the boot model comes from the snapshot recents"
    );

    front.open_model_picker();
    assert_eq!(
        front
            .state
            .model_choices()
            .iter()
            .map(|choice| choice.id.as_str())
            .collect::<Vec<_>>(),
        ["m0", "m1", "m2"]
    );
}
#[test]
fn prepared_provider_selection_survives_picker_changes_before_first_call() {
    let mut front = Frontend::with_config(session(), configured(2, &[], &[]));
    let binding = Arc::new(Mutex::new(LiveSelection {
        config: front.config_snapshot(),
        config_path: None,
        provider_settings: nxa_config::settings::ProviderSettings {
            fallback_call_timeout_seconds: 123,
            ..Default::default()
        },
        active_model: Some("m0".to_owned()),
        demo: false,
        pending_run: None,
        pending_run_id: None,
    }));
    front.attach_live(
        RunSelection::from_handle(binding.clone()),
        None,
        ExecutionMode::Local,
    );

    front.prepare_run_selection();
    front.select_model("m1");
    assert!(
        !front.prepare_run_selection(),
        "a second submit cannot replace the pending run identity"
    );
    front.clear_unaccepted_selection(false);

    let mut binding = binding.lock().expect("selection lockable");
    let captured = binding.pending_run.take().expect("submit snapshot");
    assert_eq!(captured.active_model.as_deref(), Some("m0"));
    assert_eq!(binding.active_model.as_deref(), Some("m1"));
    assert_eq!(
        captured.provider_settings.fallback_call_timeout_seconds,
        123
    );
    assert_eq!(binding.provider_settings, captured.provider_settings);
}
#[tokio::test]
async fn composer_submit_adopts_the_run_and_clears_the_draft() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.focus = Focus::Composer;
    front.state.composer_type('h');
    front.state.composer_type('i');

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(front.request_counter, 1, "the submit has its own identity");
    assert_eq!(front.state.composer(), "", "the accepted draft is cleared");
    assert!(
        front.merger.active_run().is_some(),
        "only an accepted reply adopts a run"
    );
    assert_eq!(user_line_count(&front), 1, "the draft is recorded once");
}
#[tokio::test]
async fn blocked_discovery_keeps_submit_input_and_cancel_responsive() {
    let (started, discovery_started) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let provider = Arc::new(BlockedDiscovery {
        started: Mutex::new(Some(started)),
        release: Mutex::new(Some(blocked)),
    });
    let config = RuntimeConfig {
        limits: tui_runtime_limits(),
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let (runtime, mut streams) = Runtime::try_new(config, provider, vec![]).unwrap();
    let runtime = BackendSession::from_runtime(runtime);
    let mut front = Frontend::new(session());
    type_draft(&mut front, "first");
    tokio::time::timeout(
        Duration::from_secs(1),
        handle_key(&mut front, &runtime, press(KeyCode::Enter)),
    )
    .await
    .expect("submit must not wait for discovery");
    let run = front.merger.active_run().unwrap().clone();
    assert_eq!(front.state.composer(), "");
    assert_eq!(user_line_count(&front), 1);
    tokio::time::timeout(Duration::from_secs(1), discovery_started)
        .await
        .unwrap()
        .unwrap();

    type_draft(&mut front, "second");
    tokio::time::timeout(
        Duration::from_secs(1),
        handle_key(&mut front, &runtime, press(KeyCode::Enter)),
    )
    .await
    .expect("steering must not wait for discovery");
    assert_eq!(front.state.composer(), "");
    assert_eq!(front.merger.active_run(), Some(&run));
    assert_eq!(front.state.queued_prompts, 0);
    assert_eq!(user_line_count(&front), 1);
    type_draft(&mut front, "unsent");
    let command = cancel_command(front.next_request(), &run);
    let response = tokio::time::timeout(Duration::from_secs(1), runtime.handle(command))
        .await
        .expect("cancel must not wait for discovery");
    assert_eq!(response.reply(), CommandReply::Accepted);
    assert_eq!(front.state.composer(), "unsent");
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let event = streams.control.recv().await.unwrap();
            if let EventPayload::RunFinished(finished) = event.payload() {
                assert_eq!(finished.outcome(), nxa_core::RunOutcome::Cancelled);
                break;
            }
        }
    })
    .await
    .expect("cancelled run finishes after discovery returns");
}
#[tokio::test]
async fn model_picker_filters_navigates_confirms_and_cancels() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (_run, mut front) = frontend_with(configured(3, &[], &[]));
    type_command(&mut front, "m");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(front.state.overlay_open());
    assert_eq!(front.state.picker_matches().len(), 3);

    // Narrow to one row, then confirm it.
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('m'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('2'))).await);
    assert_eq!(front.state.picker_matches().len(), 1);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(!front.state.overlay_open(), "confirm closes the picker");
    assert_eq!(front.active_model.as_deref(), Some("m2"));
    assert!(
        transcript(&front).contains("model: m2"),
        "confirmation runs the exact-id selection"
    );

    // Reopen and cancel: the selection is untouched.
    type_command(&mut front, "m");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Down)).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert!(!front.state.overlay_open(), "esc dismisses");
    assert_eq!(front.active_model.as_deref(), Some("m2"));
}
#[tokio::test]
async fn model_picker_keys_never_reach_the_composer() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (_run, mut front) = frontend_with(configured(2, &[], &[]));
    type_command(&mut front, "m");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    // `a`/`d` decide approvals; behind the picker they are filter text.
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('d'))).await);
    assert_eq!(front.state.composer(), "", "the draft is untouched");
    assert_eq!(front.state.picker_filter(), "ad");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert_eq!(front.active_model.as_deref(), Some("m0"));
}
#[tokio::test]
async fn approval_arrival_dismisses_the_model_picker() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (run, mut front) = frontend_with(configured(2, &[], &[]));
    type_command(&mut front, "model");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(front.state.overlay_open());

    front.apply_events(vec![started(&run, 0), approval(&run, 1, "call-1")]);
    assert_eq!(front.focus, Focus::ApprovalCard);
    assert!(
        !front.state.overlay_open(),
        "the approval owns the keyboard, not the picker"
    );
}
#[tokio::test]
async fn viewport_insert_keys_return_to_the_composer() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (_run, mut front) = frontend_with(configured(2, &[], &[]));
    front.focus = Focus::Viewport;
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
    assert_eq!(front.focus, Focus::Composer);
    assert_eq!(front.state.composer(), "", "insert types nothing");

    front.focus = Focus::Viewport;
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('o'))).await);
    assert_eq!(front.focus, Focus::Composer);
    assert_eq!(
        front.state.composer(),
        "\n",
        "open-line starts a fresh line"
    );
}
#[tokio::test]
async fn ctrl_t_cycles_the_model_variant_in_composer_and_viewport() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.focus = Focus::Composer;
    assert_eq!(front.state.variant(), "");
    let ctrl_t = || KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert!(!handle_key(&mut front, &runtime, ctrl_t()).await);
    assert_eq!(front.state.variant(), "minimal");
    front.focus = Focus::Viewport;
    assert!(!handle_key(&mut front, &runtime, ctrl_t()).await);
    assert_eq!(front.state.variant(), "low");
    assert_eq!(front.request_counter, 0, "cycling issues no command");
}
#[tokio::test]
async fn composer_keys_edit_the_draft_and_cycle_focus() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.focus = Focus::Composer;

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
    assert!(
        !handle_key(&mut front, &runtime, ctrl('j')).await,
        "Ctrl+J is an explicit newline, never typed text"
    );
    assert_eq!(front.state.composer(), "a\n");

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Backspace)).await);
    assert_eq!(front.state.composer(), "a");

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Tab)).await);
    assert_eq!(
        front.focus,
        Focus::Composer,
        "Tab cycles the mode, not focus"
    );
    assert_eq!(
        front.state.mode().id,
        "plan",
        "build cycles to plan on the first Tab"
    );
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Tab)).await);
    assert_eq!(
        front.state.mode().id,
        "build",
        "the second Tab wraps back to build"
    );
    assert_eq!(front.focus, Focus::Composer, "mode cycling keeps focus");

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert_eq!(front.focus, Focus::Viewport, "Esc parks in the viewport");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert_eq!(
        front.focus,
        Focus::Viewport,
        "Esc in normal mode must not enter composer edit mode"
    );
    assert!(!front.state.approval_detail_open(), "Esc never decides");
    assert_eq!(front.request_counter, 0, "no focus key issues a command");
}
#[tokio::test]
async fn composer_pages_without_leaving_the_composer() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    for index in 0..30 {
        front.state.record_submitted(&format!("entry {index}"));
    }
    front.state.set_viewport(40, 8);
    front.focus = Focus::Composer;

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::PageUp)).await);
    assert_eq!(front.focus, Focus::Composer, "paging keeps typing focus");
    assert!(front.state.scrollback() > 0, "composer PgUp pages history");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::PageDown)).await);
    assert_eq!(
        front.state.scrollback(),
        0,
        "composer PgDn returns to the tail"
    );

    // Left/Right move the draft caret; folding is mouse-only, so
    // arrow keys can never disturb the draft or the selection.
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Left)).await);
    assert_eq!(front.state.composer_caret(), 0, "caret stays put on empty");
    assert_eq!(front.focus, Focus::Composer, "arrows keep typing focus");
    for char in ['a', 'b'] {
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(char))).await);
    }
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Left)).await);
    assert_eq!(front.state.composer_caret(), 1);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('X'))).await);
    assert_eq!(front.state.composer(), "aXb", "typing inserts at the caret");
    assert_eq!(
        front.request_counter, 0,
        "paging and arrows issue no command"
    );
}
#[tokio::test]
async fn approval_keys_scroll_the_detail_and_never_decide() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-approval-keys");
    let mut front = awaiting_approval(&run, "c1-0");
    front.focus = Focus::ApprovalCard;

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
    assert!(front.state.approval_detail_open(), "i opens the detail");
    for key in [
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ] {
        assert!(
            !handle_key(&mut front, &runtime, press(key)).await,
            "scrolling the expanded detail never exits the loop"
        );
    }
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
    assert!(!front.state.approval_detail_open(), "i closes the detail");

    front.focus = Focus::Viewport;
    for key in [
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ] {
        assert!(!handle_key(&mut front, &runtime, press(key)).await);
    }
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Left)).await);
    assert_eq!(front.request_counter, 0, "navigation issues no command");
    assert!(
        front.live_approval.is_some(),
        "inspection leaves the approval undecided"
    );
    assert!(
        front.state.pending_approval().is_some(),
        "the card is still awaiting a decision"
    );
}
#[tokio::test]
async fn composer_arrows_recall_submitted_inputs() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.state.record_submitted("first task");
    front.state.record_submitted("second task");
    front.focus = Focus::Composer;
    assert_eq!(front.state.composer(), "");

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Up)).await);
    assert_eq!(front.focus, Focus::Composer, "Up keeps typing focus");
    assert_eq!(front.state.composer(), "second task");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Up)).await);
    assert_eq!(front.state.composer(), "first task");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Up)).await);
    assert_eq!(
        front.state.composer(),
        "first task",
        "recall stops at the oldest"
    );
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Down)).await);
    assert_eq!(front.state.composer(), "second task");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Down)).await);
    assert_eq!(
        front.state.composer(),
        "",
        "Down past newest restores the draft"
    );
    assert_eq!(front.request_counter, 0, "recall issues no command");
}
#[test]
fn composer_hit_accounts_for_scrolled_rows_and_columns() {
    let mut state = AppState::new();
    for ch in "first\n中文abcdef".chars() {
        if ch == '\n' {
            state.composer_newline();
        } else {
            state.composer_type(ch);
        }
    }
    state.set_pointer_geometry(nxa_tui::state::PointerGeometry {
        composer_x: 0,
        composer_y: 0,
        composer_rows: 1,
        composer_scroll_y: 1,
        composer_scroll_x: 4,
        ..Default::default()
    });
    assert_eq!(composer_hit(&state, 1, 1), Some(8));
    assert_eq!(composer_hit(&state, 3, 1), Some(10));
}
#[tokio::test]
async fn ctrl_c_copies_a_live_selection_silently_before_the_draft() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.clipboard_writer = |text, _| {
        assert_eq!(text, "hello");
        true
    };
    type_draft(&mut front, "hello world");
    let mut terminal = fixed_terminal();
    draw(&mut terminal, &mut front).expect("frame draws");
    let geo = front.state.pointer_geometry();
    let row = geo.composer_y + 1;
    let at = |kind, column| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Down(MouseButton::Left), geo.composer_x + 1)
    ));
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Drag(MouseButton::Left), geo.composer_x + 6)
    ));
    assert_eq!(
        front.state.composer_selection_text().as_deref(),
        Some("hello")
    );
    // The first Ctrl+C copies the live selection silently: the
    // draft survives and the loop stays up.
    assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
    assert_eq!(front.state.text_selection(), None, "highlight cleared");
    assert_eq!(
        front.state.toast(),
        Some("copied 5 chars"),
        "the copy confirms with a toast"
    );
    assert_eq!(front.state.composer(), "hello world", "draft untouched");
    assert!(
        !transcript(&front).contains("copied"),
        "the copy reports nothing"
    );
    // The next Ctrl+C resumes the documented order: draft first.
    assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
    assert_eq!(front.state.composer(), "", "draft cleared second");
}
#[test]
fn clipboard_helper_prefers_platform_tools_in_order() {
    // Nothing installed: no helper, OSC 52 fallback applies.
    assert_eq!(clipboard_command(&|_| false), None);
    #[cfg(target_os = "macos")]
    {
        let probe = |name: &str| name == "pbcopy";
        assert_eq!(clipboard_command(&probe), Some(("pbcopy", &[] as &[&str])));
    }
    #[cfg(target_os = "linux")]
    {
        let none = |_: &str| false;
        assert_eq!(clipboard_command(&none), None);
        let xclip = |name: &str| name == "xclip";
        assert_eq!(
            clipboard_command(&xclip),
            Some(("xclip", &["-selection", "clipboard"] as &[&str]))
        );
        // Wayland first when both exist.
        let both = |name: &str| name == "wl-copy" || name == "xclip";
        assert_eq!(clipboard_command(&both), Some(("wl-copy", &[] as &[&str])));
    }
}
#[test]
fn mouse_drag_selects_body_text_and_release_toasts_silently() {
    let mut front = Frontend::new(session());
    front.clipboard_writer = |text, _| {
        assert_eq!(text, "selectable");
        true
    };
    front.state.notice("selectable words here");
    let mut terminal = fixed_terminal();
    draw(&mut terminal, &mut front).expect("frame draws");
    let geo = front.state.pointer_geometry();
    assert!(geo.content_len > 0, "content rows exist");
    // The body line reads "  selectable words here": drag over
    // "selectable" (columns 2..12 of content row 1).
    let row = geo.body_y + geo.content_offset as u16 + 1;
    let press = |column| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let drag = |column| MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    assert!(handle_mouse(&mut front, press(geo.body_x + 2)));
    assert!(handle_mouse(&mut front, drag(geo.body_x + 12)));
    assert!(handle_mouse(
        &mut front,
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: geo.body_x + 12,
            row,
            modifiers: KeyModifiers::empty(),
        }
    ));
    assert_eq!(
        front.state.toast(),
        Some("copied 10 chars"),
        "release confirms with a toast"
    );
    assert_eq!(
        front.state.text_selection(),
        None,
        "the highlight clears with the copy"
    );
    assert!(
        !transcript(&front).contains("copied"),
        "the transcript stays clean"
    );
}
#[test]
fn mouse_drag_maps_wide_glyph_cells_to_characters() {
    // "  \u{4e2d}\u{6587}\u{6d4b}\u{8bd5}\u{5185}\u{5bb9}": cells 2-3, 4-5, 6-7,
    // 8-9, 10-11, 12-13. A cell drag 4..10 must yank chars 1..4.
    let mut front = Frontend::new(session());
    front.clipboard_writer = |text, _| {
        assert_eq!(text, "文测试");
        true
    };
    front
        .state
        .notice("\u{4e2d}\u{6587}\u{6d4b}\u{8bd5}\u{5185}\u{5bb9}");
    let mut terminal = fixed_terminal();
    draw(&mut terminal, &mut front).expect("frame draws");
    let geo = front.state.pointer_geometry();
    let row = geo.body_y + geo.content_offset as u16 + 1;
    let at = |kind, column| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Down(MouseButton::Left), geo.body_x + 4)
    ));
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Drag(MouseButton::Left), geo.body_x + 10)
    ));
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Up(MouseButton::Left), geo.body_x + 10)
    ));
    assert_eq!(
        front.state.toast(),
        Some("copied 3 chars"),
        "three wide glyphs copied"
    );
}
#[test]
fn mouse_drag_selects_the_composer_draft_and_release_toasts() {
    let mut front = Frontend::new(session());
    front.clipboard_writer = |text, _| {
        assert_eq!(text, "hello");
        true
    };
    type_draft(&mut front, "hello world");
    let mut terminal = fixed_terminal();
    draw(&mut terminal, &mut front).expect("frame draws");
    let geo = front.state.pointer_geometry();
    let row = geo.composer_y + 1;
    let at = |kind, column| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Down(MouseButton::Left), geo.composer_x + 1)
    ));
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Drag(MouseButton::Left), geo.composer_x + 6)
    ));
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Up(MouseButton::Left), geo.composer_x + 6)
    ));
    assert_eq!(
        front.state.toast(),
        Some("copied 5 chars"),
        "the draft substring is copied"
    );
    assert!(
        !transcript(&front).contains("copied"),
        "the transcript stays clean"
    );
    // A bare click copies nothing and reports nothing.
    let before = transcript(&front).len();
    assert!(handle_mouse(
        &mut front,
        at(MouseEventKind::Down(MouseButton::Left), geo.composer_x + 1)
    ));
    assert!(!handle_mouse(
        &mut front,
        at(MouseEventKind::Up(MouseButton::Left), geo.composer_x + 1)
    ));
    assert_eq!(transcript(&front).len(), before, "bare clicks stay silent");
}
#[test]
fn mouse_wheel_scrolls_the_viewport_without_moving_focus() {
    let mut front = Frontend::new(session());
    for index in 0..30 {
        front.state.record_submitted(&format!("entry {index}"));
    }
    front.state.set_viewport(40, 8);
    front.focus = Focus::Composer;
    let wheel = |kind| MouseEvent {
        kind,
        column: 0,
        row: 0,
        modifiers: KeyModifiers::empty(),
    };
    assert!(handle_mouse(&mut front, wheel(MouseEventKind::ScrollUp)));
    assert!(front.state.scrollback() > 0, "wheel up scrolls history");
    assert_eq!(front.focus, Focus::Composer, "the wheel never steals focus");
    assert!(handle_mouse(&mut front, wheel(MouseEventKind::ScrollDown)));
    assert_eq!(
        front.state.scrollback(),
        0,
        "wheel down returns to the tail"
    );
    assert!(!handle_mouse(&mut front, wheel(MouseEventKind::Moved)));
}
#[tokio::test]
async fn session_directory_key_requires_full_detail_and_a_published_directory() {
    let (runtime, _streams) = build_runtime().unwrap();
    let mut front = awaiting_approval(&run_id("run-directory-key"), "c1-0");
    front.focus = Focus::ApprovalCard;
    handle_key(&mut front, &runtime, press(KeyCode::Char('s'))).await;
    assert_eq!(front.request_counter, 0);
    assert!(front.live_approval.is_some());
    front.state.set_approval_geometry(ApprovalGeometry {
        inner_width: 80,
        inner_rows: 10,
        detail_rows: 6,
        clipped: false,
    });
    handle_key(&mut front, &runtime, press(KeyCode::Char('s'))).await;
    assert_eq!(front.request_counter, 0);
    assert!(
        front.live_approval.is_some(),
        "strict approval offers no directory grant"
    );
    front.live_approval.as_mut().unwrap().1.session_directory = Some("/etc".to_owned());
    handle_key(&mut front, &runtime, press(KeyCode::Char('s'))).await;
    assert_eq!(front.request_counter, 1);
    assert!(transcript(&front).contains("decision reply"));
}
#[tokio::test]
async fn escape_closes_suggestions_without_changing_focus_or_input() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.focus = Focus::Viewport;
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
    assert!(!front.state.completions().is_empty());
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert!(front.state.completions().is_empty());
    assert!(front.state.colon_pending());
    assert_eq!(front.focus, Focus::Viewport);
}
#[tokio::test]
async fn vim_viewport_jumps_and_half_page_keys_are_scoped_to_viewport() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    for index in 0..40 {
        front
            .state
            .record_submitted(&format!("history entry {index}"));
    }
    let mut terminal = fixed_terminal();
    front.focus = Focus::Viewport;
    draw(&mut terminal, &mut front).expect("render establishes viewport geometry");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
    assert!(front.state.scrollback() > 0, "gg jumps to the history top");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('G'))).await);
    assert_eq!(front.state.scrollback(), 0, "G returns to the live tail");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('H'))).await);
    let top = front.state.scrollback();
    assert!(top > 0, "H jumps to the top");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('M'))).await);
    assert!(front.state.scrollback() < top, "M jumps to the middle");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('L'))).await);
    assert_eq!(front.state.scrollback(), 0, "L jumps to the bottom");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
    assert!(!handle_key(&mut front, &runtime, ctrl('d')).await);
    assert!(front.state.scrollback() > 0, "Ctrl+D scrolls half a page");
    assert_eq!(front.request_counter, 0, "navigation never submits work");
}
