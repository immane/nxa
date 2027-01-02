use super::*;

#[tokio::test]
async fn session_delete_command_refuses_active_and_background_live_slots() {
    let directory = session_store_test_directory();
    let mut sessions = registry();
    sessions
        .slots
        .push(slot("s2", "sess-test-2", sessions.backend.template()));
    let checkpoints = [
        saved_checkpoint("sess-test-1"),
        saved_checkpoint("sess-test-2"),
    ];
    install_store(&mut sessions, open_saved_store(&directory, &checkpoints));

    for checkpoint in &checkpoints {
        execute_session_command(
            &mut sessions,
            &SessionArgs::Delete(checkpoint.session().as_str().to_owned()),
        )
        .await;
    }

    let notices = transcript(&sessions.active().front);
    assert_eq!(
        notices
            .matches("cannot delete a session open in this TUI")
            .count(),
        2
    );
    assert!(!notices.contains("deleted saved session"));
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions.active, 0);
    drop(sessions);

    let store = open_saved_store(&directory, &[]);
    for checkpoint in checkpoints {
        assert_eq!(
            store
                .load_session(checkpoint.session())
                .expect("live history retained"),
            checkpoint
        );
    }
    drop(store);
    std::fs::remove_dir_all(directory).expect("remove test store");
}
#[tokio::test]
async fn session_delete_command_removes_an_old_saved_session_only() {
    let directory = session_store_test_directory();
    let live = saved_checkpoint("sess-test-1");
    let old = saved_checkpoint("sess-old");
    let mut sessions = registry();
    install_store(
        &mut sessions,
        open_saved_store(&directory, &[live.clone(), old.clone()]),
    );

    execute_session_command(&mut sessions, &SessionArgs::Delete("sess-old".to_owned())).await;
    finish_maintenance(&mut sessions).await;

    assert!(transcript(&sessions.active().front).contains("deleted saved session sess-old"));
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions.active, 0);
    drop(sessions);

    let store = open_saved_store(&directory, &[]);
    let saved = store.list_sessions(10).expect("list remaining sessions");
    assert_eq!(saved.len(), 1);
    assert_eq!(&saved[0].session, live.session());
    assert!(store.load_session(old.session()).is_err());
    assert_eq!(
        store
            .load_session(live.session())
            .expect("live history retained"),
        live
    );
    drop(store);
    std::fs::remove_dir_all(directory).expect("remove test store");
}
#[test]
fn session_commands_answer_inline_without_quitting() {
    let mut sessions = registry();
    assert!(!handle_session_command(&mut sessions, &SessionArgs::Show));
    assert!(
        transcript(&sessions.active().front).contains("session s1 (sess-test-1)"),
        "show names the active session and its runtime id"
    );

    assert!(!handle_session_command(&mut sessions, &SessionArgs::Usage));
    assert!(
        transcript(&sessions.active().front).contains(":session new"),
        "usage explains instead of guessing"
    );

    assert!(!handle_session_command(
        &mut sessions,
        &SessionArgs::Switch("nope".to_owned())
    ));
    assert!(
        transcript(&sessions.active().front).contains("unknown session nope"),
        "unknown targets name themselves and hint at the list"
    );

    assert!(!handle_session_command(
        &mut sessions,
        &SessionArgs::Switch("1".to_owned())
    ));
    assert!(
        transcript(&sessions.active().front).contains("already on session s1"),
        "re-selecting the active slot is a no-op notice"
    );

    assert!(!handle_session_command(&mut sessions, &SessionArgs::New));
    assert_eq!(sessions.active, 1);
    assert!(!handle_session_command(&mut sessions, &SessionArgs::List));
    let listed = transcript(&sessions.active().front);
    assert!(
        listed.contains("s1 (sess-test-1)") && listed.contains("[active]"),
        "the list marks the active slot: {listed:?}"
    );

    assert!(!handle_session_command(
        &mut sessions,
        &SessionArgs::Switch("s1".to_owned())
    ));
    assert_eq!(sessions.active, 0);
    assert!(
        transcript(&sessions.active().front).contains("switched to session s1"),
        "switching announces the arrival in the target history"
    );
}
#[tokio::test]
async fn slash_prefix_is_prompt_text_not_a_desktop_command() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    type_draft(&mut front, "/help");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(
        front.request_counter, 1,
        "slash input is submitted as a task"
    );
    assert_eq!(front.state.composer(), "", "the accepted task is cleared");
    assert_eq!(user_line_count(&front), 1);
    assert!(
        !transcript(&front).contains("/model —"),
        "slash input was not routed to local help"
    );
}
#[tokio::test]
async fn desktop_model_commands_open_picker_and_set_exact_id() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (_run, mut front) = frontend_with(configured(2, &[], &[]));
    assert_eq!(front.active_model.as_deref(), Some("m0"));

    type_command(&mut front, "m");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(front.request_counter, 0, "opening the picker is local");
    assert!(front.state.overlay_open(), "bare :m opens the picker");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(!front.state.overlay_open(), "confirming closes the picker");
    assert!(
        transcript(&front).contains("model: m0"),
        "confirming the first row selects it"
    );

    type_command(&mut front, "model set m1");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(front.active_model.as_deref(), Some("m1"));
    assert_eq!(front.state.active_model(), Some("m1"), "display follows");
    assert_eq!(front.request_counter, 0, "switching is local");

    type_command(&mut front, "model set ghost");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(
        front.active_model.as_deref(),
        Some("m1"),
        "failed switch keeps"
    );
    assert!(
        transcript(&front).contains("unknown model"),
        "failures name the fix"
    );
    assert!(
        transcript(&front).contains("m0"),
        "failures list what exists"
    );
}
#[tokio::test]
async fn desktop_commands_wait_for_enter_and_escape_cancels() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (_run, mut front) = frontend_with(configured(2, &[], &[]));
    front.focus = Focus::Viewport;

    // Typing a command has no side effects until Enter.
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('m'))).await);
    assert!(!front.state.overlay_open());
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(front.state.overlay_open());
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);

    // Single q never quits; only the executed :q command does.
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('q'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
    for char in "q".chars() {
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(char))).await);
    }
    assert!(handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
}
#[cfg(unix)]
#[tokio::test]
async fn local_skill_preview_opens_without_submitting_or_recording_its_body() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    // An older stdio child without `skills-catalog` keeps the local read.
    front.backend_is_stdio = true;
    let dir = temp_config_dir("local-skills");
    let path = dir.join("config.json");
    let skill = dir.join("skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: review\ndescription: Review changes\n---\nPrivate preview",
    )
    .unwrap();
    front.user_config.lock().unwrap().path = Some(path.clone());
    let (_, list) = local_skill_document(Some(&path), None).unwrap();
    assert!(list.contains("user:review — Review changes"));
    assert!(!list.contains("Private preview"));
    let (_, preview) = local_skill_document(Some(&path), Some("user:review")).unwrap();
    assert_eq!(preview, "Private preview");
    assert!(local_skill_document(Some(&path), Some("project:review")).is_err());
    type_command(&mut front, "skills user:review");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(front.state.help_open());
    assert!(front.state.active_run().is_none());
    assert!(!transcript(&front).contains("Private preview"));
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert!(!front.state.help_open());
    std::fs::remove_dir_all(dir).unwrap();
}
#[cfg(not(unix))]
#[tokio::test]
async fn local_skills_report_unsupported_on_windows() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.backend_is_stdio = true;
    let message = "Local Skills are unavailable on this platform.";
    assert_eq!(local_skill_document(None, None), Err(message));
    assert_eq!(
        local_skill_document(None, Some("user:review")),
        Err(message)
    );
    type_command(&mut front, "skills user:review");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(!front.state.help_open());
    assert!(front.state.active_run().is_none());
    assert!(
        transcript(&front).contains(message),
        "{}",
        transcript(&front)
    );
}
#[tokio::test]
async fn stdio_skills_dialog_and_preview_use_the_child_ops() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.backend_is_stdio = true;
    let (client, fake) = test_catalog_client(&[]);
    front.stdio_skills = Some(client);

    type_command(&mut front, "skills");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(front.state.help_open());
    let (title, text) = front
        .state
        .local_document()
        .expect("the child catalog opens a dialog");
    assert_eq!(title, "Skills");
    assert!(text.contains("user:review — Child review"), "{text}");
    assert!(!text.contains("Child body"));

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    type_command(&mut front, "skills user:review");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    let (title, text) = front
        .state
        .local_document()
        .expect("the child preview opens a dialog");
    assert_eq!(title, "Skill preview · user:review");
    assert_eq!(text, "Child body");
    assert_eq!(fake.calls(), ["skills.list", "skills.preview"]);
    assert!(front.state.active_run().is_none());
}
#[tokio::test]
async fn stdio_completion_uses_the_child_and_drops_a_stale_reply() {
    let mut front = Frontend::new(session());
    front.backend_is_stdio = true;
    front.state.set_project_dir("/workspace");
    let (client, fake) = test_catalog_client(&["src/main.rs"]);
    front.stdio_path_completion = Some(client);
    front.state.composer_type('@');
    front.state.composer_type('s');
    front.refresh_file_completions();

    let mut applied = false;
    for _ in 0..100 {
        tokio::task::yield_now().await;
        if front.poll_file_completions() {
            applied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(applied, "the child reply is applied");
    assert_eq!(fake.calls(), ["project.complete"]);
    assert_eq!(
        front
            .state
            .completions()
            .iter()
            .map(|item| item.insert.as_str())
            .collect::<Vec<_>>(),
        ["src/main.rs"]
    );

    // A reply bound to an older prefix/generation never replaces the
    // newer candidate set.
    front.cancel_file_completions();
    front.state.composer_type('n');
    front.completion_generation = 2;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    sender
        .send(Ok(nxa_wire::ProjectCompletion {
            paths: vec!["old-prefix.txt".to_owned()],
            truncated: false,
        }))
        .expect("stale reply is deliverable");
    front.pending_completion = Some(PendingCompletion {
        generation: 1,
        query: "s".to_owned(),
        receiver,
    });
    assert!(!front.poll_file_completions(), "the stale reply is dropped");
    assert!(
        front
            .state
            .completions()
            .iter()
            .all(|item| item.insert != "old-prefix.txt")
    );

    let (sender, receiver) = tokio::sync::oneshot::channel();
    sender
        .send(Ok(nxa_wire::ProjectCompletion {
            paths: vec!["new-prefix.txt".to_owned()],
            truncated: false,
        }))
        .expect("current reply is deliverable");
    front.pending_completion = Some(PendingCompletion {
        generation: 2,
        query: "sn".to_owned(),
        receiver,
    });
    assert!(front.poll_file_completions(), "the current reply applies");
    assert_eq!(
        front
            .state
            .completions()
            .iter()
            .map(|item| item.insert.as_str())
            .collect::<Vec<_>>(),
        ["new-prefix.txt"]
    );
}
#[test]
fn older_stdio_child_keeps_local_completion_and_skills_fallback() {
    let root = std::env::temp_dir().join(format!(
        "nxa-tui-old-stdio-{}-{}",
        std::process::id(),
        SESSION_NONCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "contents").unwrap();
    let mut front = Frontend::new(session());
    front.backend_is_stdio = true;
    front
        .state
        .set_project_dir(root.to_string_lossy().into_owned());
    front.state.composer_type('@');
    for ch in "src/mai".chars() {
        front.state.composer_type(ch);
    }
    front.refresh_file_completions();
    assert_eq!(
        front
            .state
            .completions()
            .iter()
            .map(|item| item.insert.as_str())
            .collect::<Vec<_>>(),
        ["src/main.rs"],
        "without project-complete the local scan is retained"
    );
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
async fn slash_usage_reports_observed_counters_or_their_absence() {
    use nxa_core::{RunId, SessionId, Usage, UsageFinality};
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    type_command(&mut front, "usage");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(
        transcript(&front).contains("no usage observed yet"),
        "absence is explicit"
    );

    let run = RunId::new("run-usage").expect("valid");
    front.merger.adopt(&run);
    front.apply_events(vec![started(&run, 0)]);
    let usage = RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        run,
        1,
        EventPayload::UsageUpdated(Usage::new(Some(10), None, UsageFinality::Final)),
    );
    front.apply_events(vec![usage]);
    type_command(&mut front, "usage");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(
        transcript(&front).contains("in:10 out:?"),
        "unknown stays unknown, never zero"
    );
}
#[tokio::test]
async fn slash_unknown_names_help() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    type_command(&mut front, "frobnicate");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(front.request_counter, 0, "unknown routes locally too");
    assert!(
        transcript(&front).contains("unknown command :frobnicate"),
        "the word is echoed for correction"
    );
    assert!(transcript(&front).contains(":help"));
}
#[tokio::test]
async fn command_suggestions_complete_but_wait_for_enter() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let (_run, mut front) = frontend_with(configured(2, &[], &[]));
    front.focus = Focus::Viewport;
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('m'))).await);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('o'))).await);
    assert!(
        front
            .state
            .completions()
            .iter()
            .any(|item| item.insert == "model")
    );
    assert!(!front.state.overlay_open(), "typing only shows suggestions");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(front.state.command_line(), Some("model"));
    assert!(!front.state.overlay_open(), "first Enter only completes");
    assert_eq!(front.focus, Focus::Viewport);
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(front.state.overlay_open(), "second Enter executes :m");
}
#[tokio::test]
async fn session_new_executes_and_dismisses_command_completion_surface() {
    let mut sessions = registry();
    sessions.active_mut().front.focus = Focus::Viewport;
    for key in ":session new"
        .chars()
        .map(KeyCode::Char)
        .chain([KeyCode::Enter])
    {
        let slot = sessions.active_mut();
        assert!(!handle_key(&mut slot.front, &slot.backend, press(key)).await);
    }
    let commands = sessions.active_mut().front.take_session_cmds();
    assert_eq!(commands, vec![SessionArgs::New]);
    for command in &commands {
        execute_session_command(&mut sessions, command).await;
    }

    let active = sessions.active();
    assert_eq!(sessions.active, 1);
    assert_eq!(active.front.state.session_label(), Some("s2"));
    assert!(active.front.state.command_line().is_none());
    assert!(active.front.state.completions().is_empty());
    assert!(transcript(&active.front).contains("new conversation · s2"));
}
#[tokio::test]
async fn help_command_opens_modal_and_escape_closes_it_without_transcript_text() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.focus = Focus::Viewport;
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
    for ch in "help".chars() {
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(ch))).await);
    }
    let transcript_before = front.state.transcript().len();
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert!(front.state.help_open());
    assert_eq!(front.state.transcript().len(), transcript_before);

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('j'))).await);
    assert!(
        front.state.help_open(),
        "modal navigation stays in the dialog"
    );
    assert_eq!(front.state.composer(), "", "keys cannot reach the composer");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert!(!front.state.overlay_open());
    assert_eq!(front.focus, Focus::Viewport);
}
