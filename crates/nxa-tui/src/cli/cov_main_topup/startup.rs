use super::*;

#[cfg(feature = "container")]
#[test]
fn container_startup_failure_keeps_terminal_io_context() {
    let error = startup_error_with_terminal_context(
        Some(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "terminal draw failed",
        )),
        io::Error::new(io::ErrorKind::NotFound, "image missing"),
    );
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(
        error.to_string(),
        "image missing; terminal I/O also failed: terminal draw failed"
    );

    let startup_only = startup_error_with_terminal_context(
        None,
        io::Error::new(io::ErrorKind::NotFound, "image missing"),
    );
    assert_eq!(startup_only.to_string(), "image missing");
}
#[test]
fn boot_model_prefers_recent_then_favourites_then_admission_order() {
    assert_eq!(boot_model(&UserConfig::default_config()), None);
    assert_eq!(
        boot_model(&user_config_snapshot(&configured(3, &[], &[]).user_config)).as_deref(),
        Some("m0"),
        "with nothing ranked, the first configured model boots"
    );
    assert_eq!(
        boot_model(&user_config_snapshot(
            &configured(3, &[], &["m2"]).user_config
        ))
        .as_deref(),
        Some("m2"),
        "a favourite beats admission order"
    );
    assert_eq!(
        boot_model(&user_config_snapshot(
            &configured(3, &["m1"], &["m2"]).user_config
        ))
        .as_deref(),
        Some("m1"),
        "recent beats favourites"
    );
}
#[test]
fn startup_frontend_records_the_project_directory() {
    let (_run, front) = frontend_with(configured(0, &[], &[]));
    assert!(
        front.state.project_dir().is_some(),
        "the header names the jail scope from the first frame"
    );
}
#[test]
fn cycling_without_configured_models_notices_and_changes_nothing() {
    let mut front = Frontend::with_config(session(), defaults_config());
    front.focus = Focus::Viewport;
    assert!(front.active_model.is_none());

    front.cycle_model();
    assert!(front.active_model.is_none(), "no selection is invented");
    assert!(transcript(&front).contains("no configured models"));
}
#[test]
fn old_stdio_child_keeps_the_bind_at_create_notice() {
    let mut old = Frontend::with_config(session(), configured(2, &[], &[]));
    old.backend_is_stdio = true;
    old.stdio_submit_model = false;
    old.cycle_model();
    assert!(
        transcript(&old).contains("model changes apply to the next new conversation"),
        "an older child still reports the revision-1 limitation"
    );

    let mut current = Frontend::with_config(session(), configured(2, &[], &[]));
    current.backend_is_stdio = true;
    current.stdio_submit_model = true;
    current.cycle_model();
    assert!(
        !transcript(&current).contains("model changes apply to the next new conversation"),
        "a submit-model child applies the change to the next run"
    );
}
#[test]
fn workspace_header_comes_from_the_reported_child_root() {
    let mut front = Frontend::with_config(session(), defaults_config());
    front.apply_workspace_root(Some("/canonical/workspace"));
    assert_eq!(front.state.project_dir(), Some("/canonical/workspace"));
    front.apply_workspace_root(None);
    assert_eq!(
        front.state.project_dir(),
        None,
        "a child reporting no root must not keep the TUI process directory"
    );
}
#[test]
fn stdio_config_record_use_is_sent_once_per_run() {
    let mut front = Frontend::with_config(session(), defaults_config());
    let (client, fake) = backend::ConfigClient::test(test_config_snapshot());
    front.stdio_config = Some(client);
    let run = run_id("run-stdio-config");
    front.merger.adopt(&run);
    front.run_models.insert(run.clone(), "m1".to_owned());

    assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
    assert_eq!(fake.calls(), ["config.record-use"]);
    front.record_model_use(&run);
    assert_eq!(
        fake.calls(),
        ["config.record-use"],
        "a run records its use exactly once through the child"
    );
}
#[test]
fn stdio_config_save_failure_keeps_the_snapshot_and_shows_the_existing_notice() {
    let mut front = Frontend::with_config(session(), defaults_config());
    let (client, fake) = backend::ConfigClient::test(test_config_snapshot());
    fake.fail_next_save();
    front.stdio_config = Some(client);
    let run = run_id("run-stdio-save-failed");
    front.merger.adopt(&run);
    front.run_models.insert(run.clone(), "m1".to_owned());

    assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
    assert!(transcript(&front).contains("config save failed"));
    assert_eq!(
        front
            .config_snapshot()
            .models()
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["m0", "m1", "m2"],
        "the rejected reply's snapshot still refreshes the presentation"
    );
}
#[test]
fn older_stdio_child_without_config_capability_keeps_local_document_writes() {
    let directory = temp_config_dir("older-child-local");
    let path = directory.join("config.json");
    let config = configured(3, &[], &[]);
    config.user_config.lock().expect("config lockable").path = Some(path.clone());
    let (run, mut front) = frontend_with(config);
    front.backend_is_stdio = true;
    front.stdio_submit_model = false;
    assert!(front.stdio_config.is_none());
    front.run_models.insert(run.clone(), "m1".to_owned());

    assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
    let persisted = nxa_config::load(&path)
        .expect("the document is readable")
        .expect("it exists");
    assert_eq!(
        persisted.recent(),
        ["m1".to_owned()],
        "without the config capability the local document is still written"
    );
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
}
#[test]
fn an_unwritable_config_path_is_a_notice_and_never_a_crash() {
    let config = configured(2, &[], &[]);
    let directory = temp_config_dir("failed-save");
    // Atomic replacement cannot overwrite a directory.
    let path = directory.join("config.json");
    std::fs::create_dir(&path).expect("blocking directory is creatable");
    config.user_config.lock().expect("config lockable").path = Some(path);
    let (run, mut front) = frontend_with(config);
    front.active_model = Some("m1".to_owned());
    front.run_models.insert(run.clone(), "m1".to_owned());

    assert!(
        front.apply_events(vec![started(&run, 0), finished(&run, 1)]),
        "the terminal outcome is applied"
    );
    let lines = transcript(&front);
    assert!(
        lines.contains("config save failed"),
        "a failed write is reported, not fatal"
    );
    assert!(
        lines.contains("finished: Completed"),
        "the run's outcome is still presented: {lines}"
    );
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
}
#[test]
fn a_missing_config_file_starts_on_defaults_without_an_error() {
    let directory = temp_config_dir("missing-file");
    let loaded =
        session_config_at(Some(directory.join("config.json"))).expect("a missing file is fine");
    assert_eq!(loaded.active_model, None);
    assert!(
        user_config_snapshot(&loaded.user_config)
            .models()
            .is_empty(),
        "defaults carry no models"
    );
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
}
#[test]
fn an_invalid_config_file_is_an_explicit_startup_error() {
    let directory = temp_config_dir("invalid-file");
    let path = directory.join("config.json");
    std::fs::write(&path, "{ not json").expect("temporary document written");
    let error = session_config_at(Some(path.clone()))
        .expect_err("a present but broken document must not start silently");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        !error.to_string().contains("not json"),
        "the diagnostic does not echo the document: {error}"
    );
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
}
#[tokio::test]
async fn container_execution_selects_the_next_task_mode() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.execution = ExecutionMode::Container;
    front.focus = Focus::Composer;
    let before = front.state.mode().id.clone();

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Tab)).await);
    assert_ne!(front.state.mode().id, before);
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|entry| entry.contains("next task will switch container access mode"))
    );
}
#[test]
fn tool_header_click_expands_on_release_and_drag_does_not_fold() {
    use nxa_core::{EffectState, Evidence, ExecutionStatus, ToolFinishedInfo, ToolOutcome};
    let mut front = Frontend::new(session());
    let run = run_id("run-tool-click");
    front.state.apply_event(&started(&run, 0));
    let output = (0..20)
        .map(|n| format!("output-{n}"))
        .collect::<Vec<_>>()
        .join("\n");
    front.state.apply_event(&RunEvent::new(
        session(),
        run.clone(),
        1,
        EventPayload::ToolFinished(ToolFinishedInfo {
            call: CallId::new("call-click").unwrap(),
            outcome: ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownNotApplied,
                Evidence::HostObserved,
                output,
                false,
            )
            .unwrap(),
        }),
    ));
    let mut terminal = fixed_terminal();
    for expanded in [true, false] {
        draw(&mut terminal, &mut front).unwrap();
        let geo = front.state.pointer_geometry();
        let window = window_lines(&front.state);
        let row = if expanded {
            window
                .iter()
                .position(|line| line.trim() == "output-19")
                .unwrap()
        } else {
            (0..window.len())
                .find(|row| front.state.tool_header_at(*row) == Some(1))
                .unwrap()
        };
        let at = |kind| MouseEvent {
            kind,
            column: geo.body_x + 1,
            row: geo.body_y + geo.content_offset as u16 + row as u16,
            modifiers: KeyModifiers::empty(),
        };
        let before = front.state.entry(1).unwrap().folded;
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Down(MouseButton::Left))
        ));
        assert_eq!(front.state.entry(1).unwrap().folded, before);
        if expanded {
            front.state.apply_event(&RunEvent::new(
                session(),
                run.clone(),
                2,
                EventPayload::UsageUpdated(nxa_core::Usage::new(
                    None,
                    None,
                    nxa_core::UsageFinality::Provisional,
                )),
            ));
            assert!(
                front.state.text_selection().is_none(),
                "runtime updates clear selection during a click"
            );
            draw(&mut terminal, &mut front).unwrap();
        }
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Up(MouseButton::Left))
        ));
        assert_eq!(front.state.entry(1).unwrap().folded, !expanded);
        assert_eq!(front.focus, Focus::Composer);
        assert!(front.live_approval.is_none());
    }
    draw(&mut terminal, &mut front).unwrap();
    let geo = front.state.pointer_geometry();
    let window = window_lines(&front.state);
    let row = (0..window.len())
        .find(|row| front.state.tool_header_at(*row) == Some(1))
        .unwrap();
    let at = |kind, column| MouseEvent {
        kind,
        column,
        row: geo.body_y + geo.content_offset as u16 + row as u16,
        modifiers: KeyModifiers::empty(),
    };
    handle_mouse(
        &mut front,
        at(MouseEventKind::Down(MouseButton::Left), geo.body_x + 1),
    );
    handle_mouse(
        &mut front,
        at(MouseEventKind::Drag(MouseButton::Left), geo.body_x + 4),
    );
    handle_mouse(
        &mut front,
        at(MouseEventKind::Up(MouseButton::Left), geo.body_x + 4),
    );
    assert!(
        front.state.entry(1).unwrap().folded,
        "drag copies, never toggles"
    );
    assert!(body_hit(&front.state, &window, geo.body_x, geo.body_y - 1).is_none());
}
#[tokio::test]
async fn interactive_loop_shows_a_pending_workspace_added_notice_once() {
    let (runtime, _) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-loop-onboarded");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    let mut sessions = registry_with("s1", front, runtime, closed_streams());
    sessions.workspace_added.store(true, Ordering::Relaxed);
    let mut gate = RefreshGate::m0_test();
    let mut interval = interval();
    let mut terminal = fixed_terminal();

    let _ = interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval).await;

    let transcript = transcript(&sessions.active().front);
    assert_eq!(
        transcript
            .matches(crate::session_source::TUI_WORKSPACE_ADDED_NOTICE)
            .count(),
        1,
        "the confirmation is presented once and drained: {transcript}"
    );
    assert!(!sessions.workspace_added.load(Ordering::Relaxed));
}
