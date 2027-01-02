use super::*;

#[test]
fn interactive_runtime_raises_model_turns_and_run_budget() {
    let limits = tui_runtime_limits();
    assert_eq!(limits.max_model_turns_per_run, 500);
    assert_eq!(limits.max_tool_calls_per_run, 4096);
    assert_eq!(limits.max_tool_calls_per_turn, 64);
    assert_eq!(limits.run_duration, Duration::from_secs(86_400));
    assert_eq!(limits.per_tool_timeout, Duration::from_secs(3_600));
    assert_eq!(limits.retained_context_items, 8192);
    limits
        .validate()
        .expect("interactive limits remain finite and valid");
}
#[tokio::test]
async fn free_connect_requires_consent_and_never_saves_a_profile() {
    let mut front = Frontend::with_config(session(), defaults_config());
    front.catalog = Some(|preset, key| {
        assert_eq!(preset.id, "@free");
        assert!(key.is_empty());
        Ok(vec![
            "free/unknown".into(),
            "free/OVHcloud/gpt-oss-20b".into(),
            "free/Kilo/kilo-auto/free".into(),
            "free/Vireonix/auto".into(),
        ])
    });
    connect::open(&mut front);
    connect::key(&mut front, press(KeyCode::Enter));
    assert!(!connect::poll(&mut front));
    assert!(front.active_model.is_none());
    connect::key(&mut front, press(KeyCode::Enter));
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !connect::poll(&mut front) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        front.active_model.as_deref(),
        Some("free/Kilo/kilo-auto/free")
    );
    assert_eq!(front.free_alternatives, ["free/Vireonix/auto"]);
    assert!(front.config_snapshot().providers().is_empty());
    assert!(front.config_snapshot().models().is_empty());
}
#[test]
fn maintenance_worker_disconnect_reports_uncertainty_without_success() {
    let mut sessions = registry();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    sessions.maintenance = Some((sessions.active().front.session.clone(), receiver));
    drop(sender);
    assert!(sessions.poll_maintenance());
    assert!(sessions.maintenance.is_none());
    let notices = transcript(&sessions.active().front);
    assert!(notices.contains("worker failed"));
    assert!(notices.contains("do not blindly retry"));
}
#[test]
fn runtime_capability_claim_is_explicit_and_current_adapters_match_it() {
    let declared = tui_provider_capabilities();
    assert_eq!(FakeProvider::demo_two_turn().capabilities(), declared);
    let config = user_config_snapshot(&configured(1, &[], &[]).user_config);
    let profile = config
        .provider("demo-provider")
        .expect("test provider exists");
    let openai = OpenAiProvider::from_profile(profile, "demo-model")
        .expect("current adapter config builds without network");
    assert_eq!(openai.capabilities(), declared);
    assert!(adapter_satisfies_tui_requirements(&openai.capabilities()));
    for protocol in [
        nxa_config::ProtocolKind::OpenAiResponses,
        nxa_config::ProtocolKind::AnthropicMessages,
    ] {
        let mut profile = profile.clone();
        profile.protocol = protocol;
        let adapter = OpenAiProvider::from_profile(&profile, "demo-model")
            .expect("configured protocol adapter builds without network");
        assert_eq!(adapter.capabilities(), declared);
        assert!(adapter_satisfies_tui_requirements(&adapter.capabilities()));
    }
}
#[test]
fn limited_adapter_capabilities_are_refused_at_live_binding() {
    let mut limited = tui_provider_capabilities();
    limited.tool_calls = false;
    assert_eq!(
        admit_adapter((), &limited),
        Err(ErrorCategory::UnsupportedCapability)
    );

    limited = tui_provider_capabilities();
    limited.max_context_items = Some(1);
    assert_eq!(
        admit_adapter((), &limited),
        Err(ErrorCategory::UnsupportedCapability)
    );

    limited = tui_provider_capabilities();
    limited.max_output_bytes = Some(1);
    assert_eq!(
        admit_adapter((), &limited),
        Err(ErrorCategory::UnsupportedCapability)
    );

    let admitted = admit_adapter("bound", &tui_provider_capabilities())
        .expect("the current adapter contract is admitted");
    assert_eq!(admitted, "bound");
}
#[test]
fn capability_failure_maps_to_unsupported_capability() {
    match live_resolve_for_session_error(
        nxa_bootstrap::session::SessionBuildErrorKind::UnsupportedCapability,
        "provider capabilities do not satisfy runtime requirements",
    ) {
        LiveResolve::Failed(ErrorCategory::UnsupportedCapability, message) => {
            assert_eq!(
                message,
                "provider capabilities do not satisfy TUI runtime requirements"
            );
        }
        _ => panic!("a capability failure must stay an unsupported-capability failure"),
    }
    match live_resolve_for_session_error(
        nxa_bootstrap::session::SessionBuildErrorKind::CredentialUnavailable,
        "provider credential is unavailable",
    ) {
        LiveResolve::Failed(ErrorCategory::Authentication, _) => {}
        _ => panic!("a missing credential must stay retryable"),
    }
}
#[test]
#[cfg(unix)]
fn slots_sharing_one_mutation_ownership_reject_a_concurrent_claim() {
    let root = temp_config_dir("shared-mutation-ownership");
    std::fs::write(root.join("target.txt"), "before").expect("target writes");
    let first =
        nxa_tools::EditProject::bind(&root, tui_mutation_ownership().clone()).expect("first slot");
    let second =
        nxa_tools::EditProject::bind(&root, tui_mutation_ownership().clone()).expect("second slot");
    let context = |scope: &str| {
        nxa_core::ToolContext::new(
            4096,
            Duration::ZERO,
            false,
            nxa_core::ApprovedScope::new(scope).expect("scope"),
        )
        .expect("tool context")
    };
    let (_, first_lease) = first
        .prepare(&["target.txt"], &context("helper:patch"))
        .expect("first lease prepares");
    let (_, second_lease) = second
        .prepare(&["target.txt"], &context("helper:patch"))
        .expect("second lease prepares");
    first_lease
        .activate(Instant::now() + Duration::from_secs(5))
        .expect("first claim");
    assert!(
        second_lease
            .activate(Instant::now() + Duration::from_secs(5))
            .is_err(),
        "a second slot must not mutate the same target concurrently"
    );
    first_lease.revoke();
    std::fs::remove_dir_all(root).expect("temporary directory removed");
}
#[test]
fn project_dir_prefers_canonical_location_and_survives_loss() {
    let canonical = std::fs::canonicalize(".").expect("cwd canonicalizes");
    assert_eq!(
        project_dir_from(Ok(canonical.clone())),
        canonical.to_str().map(str::to_owned)
    );
    assert_eq!(
        project_dir_from(Ok(std::path::PathBuf::from("/nonexistent-nxa-dir-9f3a"))),
        Some("/nonexistent-nxa-dir-9f3a".to_owned()),
        "an unreadable directory still displays instead of hiding the scope"
    );
    assert_eq!(
        project_dir_from(Err(io::Error::new(io::ErrorKind::NotFound, "gone"))),
        None
    );
}
#[test]
fn stdio_run_models_and_recents_use_the_reply_model_exactly_once() {
    let directory = temp_config_dir("stdio-reply-model");
    let path = directory.join("config.json");
    let config = configured(3, &[], &[]);
    config.user_config.lock().expect("config lockable").path = Some(path.clone());
    let (run, mut front) = frontend_with(config);
    front.backend_is_stdio = true;
    front.stdio_submit_model = true;
    front.active_model = Some("m2".to_owned());
    let reply = CommandResponse::new(
        request("req-stdio-model"),
        CommandReply::Accepted,
        Some(run.clone()),
    )
    .with_run_model("m1".to_owned());

    assert!(settle_submit(&mut front, "hi", &reply, false));
    assert_eq!(
        front.run_models.get(&run).map(String::as_str),
        Some("m1"),
        "run attribution comes from the accepted reply"
    );
    assert_eq!(
        front.active_model.as_deref(),
        Some("m2"),
        "the picker is unchanged by the submit"
    );

    assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
    assert_eq!(
        front.config_snapshot().recent(),
        vec!["m1".to_owned()],
        "the reply model is recorded, not the later picker value"
    );
    front.record_model_use(&run);
    assert_eq!(
        front.config_snapshot().recent(),
        vec!["m1".to_owned()],
        "a run records its use exactly once"
    );
    assert!(!front.run_models.contains_key(&run));
    let persisted = nxa_config::load(&path)
        .expect("the document is readable")
        .expect("it exists");
    assert_eq!(persisted.recent(), vec!["m1".to_owned()]);
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
}
#[test]
fn terminal_before_first_provider_call_clears_only_its_run_snapshot() {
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
        RunSelection::from_handle(binding.clone()),
        None,
        ExecutionMode::Local,
    );

    assert!(front.prepare_run_selection());
    let first = run_id("cancelled-before-provider");
    let accepted = CommandResponse::new(
        front.next_request(),
        CommandReply::Accepted,
        Some(first.clone()),
    );
    assert!(settle_submit(&mut front, "first", &accepted, true));
    assert!(
        binding
            .lock()
            .expect("selection lockable")
            .pending_run_id
            .as_ref()
            == Some(&first)
    );

    assert!(front.apply_events(vec![finished(&first, 0)]));
    let binding = binding.lock().expect("selection lockable");
    assert!(binding.pending_run.is_none());
    assert!(binding.pending_run_id.is_none());
}
#[test]
fn provider_discards_snapshot_owned_by_a_different_run() {
    let mut selection = LiveSelection {
        config: user_config_snapshot(&configured(2, &[], &[]).user_config),
        config_path: None,
        provider_settings: Default::default(),
        active_model: Some("m1".to_owned()),
        demo: false,
        pending_run: None,
        pending_run_id: None,
    };
    let mut stale = selection.clone();
    stale.active_model = Some("m0".to_owned());
    selection.pending_run = Some(Box::new(stale));
    let first = run_id("first-run");
    let next = run_id("next-run");
    selection.pending_run_id = Some(first);
    let binding = Arc::new(Mutex::new(selection));

    let captured = take_selection_for_run(&binding, &next);

    assert_eq!(captured.active_model.as_deref(), Some("m1"));
    let binding = binding.lock().expect("selection lockable");
    assert!(binding.pending_run.is_none());
    assert!(binding.pending_run_id.is_none());
}
#[tokio::test]
async fn headless_drains_the_scripted_run_and_denies_its_approval() {
    let (runtime, streams) = build_runtime().expect("demo wiring is valid");
    headless(runtime, streams, defaults_config())
        .await
        .expect("the non-terminal fallback always completes");
}
#[tokio::test]
async fn desktop_q_quit_requires_enter() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.focus = Focus::Viewport;
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('q'))).await);
    type_command(&mut front, "q");
    assert!(handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    assert_eq!(front.request_counter, 0, "quitting issues no command");
}
#[tokio::test]
async fn esc_steps_back_one_rung_from_the_approval_card() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-esc-rungs");
    let mut front = awaiting_approval(&run, "c1-0");
    front.focus = Focus::ApprovalCard;

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
    assert!(front.state.approval_detail_open(), "i opens the detail");
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert!(!front.state.approval_detail_open(), "Esc closes the detail");
    assert_eq!(
        front.focus,
        Focus::ApprovalCard,
        "the card keeps focus so allow/deny stay one keypress away"
    );
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
    assert_eq!(front.focus, Focus::Viewport, "Esc returns to normal mode");
    assert!(
        front.live_approval.is_some(),
        "stepping back decides nothing"
    );
}
#[tokio::test]
async fn viewport_arrows_never_fold_or_select() {
    // Keyboard folding is removed: Left/Right/h/l are inert everywhere,
    // and only a mouse click expands or collapses a tool card.
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-arrows-inert");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    front.apply_events(vec![started(&run, 0), text(&run, 1, "hello")]);
    front.focus = Focus::Viewport;
    assert!(front.state.selected().is_none());

    for key in [
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Char('h'),
        KeyCode::Char('l'),
    ] {
        assert!(!handle_key(&mut front, &runtime, press(key)).await);
    }
    assert!(front.state.selected().is_none(), "arrows select nothing");
    assert_eq!(front.request_counter, 0, "inert arrows issue no command");
    assert!(front.state.entry_count() > 0);
}
#[test]
fn base64_encode_matches_rfc4648_vectors() {
    for (raw, encoded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("hello", "aGVsbG8="),
        ("\u{65e5}\u{672c}", "5pel5pys"),
    ] {
        assert_eq!(base64_encode(raw.as_bytes()), encoded, "{raw:?}");
    }
}
#[tokio::test]
async fn parked_approval_shortcut_focuses_without_deciding() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    for key in ['a', 'd'] {
        let mut front = awaiting_approval(&run_id("run-parked-approval"), "c1-0");
        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(key))).await);
        assert_eq!(front.focus, Focus::ApprovalCard);
        assert_eq!(front.request_counter, 0, "focus must never approve or deny");
        assert!(front.live_approval.is_some());
        assert!(transcript(&front).contains("press a or d again"));
    }
}
#[tokio::test]
async fn allow_once_stays_locked_until_the_detail_is_measured() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-locked");
    let mut front = awaiting_approval(&run, "c1-0");
    front.focus = Focus::ApprovalCard;
    assert!(
        !front.state.approval_decision_allowed(),
        "no frame has measured the card yet"
    );

    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
    assert!(
        transcript(&front).contains("allow-once locked"),
        "the locked path names the inspection key"
    );
    assert_eq!(front.request_counter, 0, "a locked key issues no command");
    assert!(front.live_approval.is_some(), "the approval still awaits");

    front.state.set_approval_geometry(ApprovalGeometry {
        inner_width: 40,
        inner_rows: 6,
        detail_rows: 6,
        clipped: false,
    });
    assert!(front.state.approval_decision_allowed());
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
    assert_eq!(front.request_counter, 1);
    assert!(
        transcript(&front).contains("decision reply"),
        "the runtime reply is surfaced"
    );
    assert!(front.live_approval.is_none(), "the decision is spent");
    assert!(front.state.pending_approval().is_none());
    assert_eq!(
        front.focus,
        Focus::Composer,
        "the spent card hands the keyboard back to the composer"
    );
}
#[tokio::test]
async fn deny_needs_no_measurement_and_allow_once_without_a_notice_is_refused() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-deny");

    let mut undecided = Frontend::new(session());
    undecided.focus = Focus::ApprovalCard;
    assert!(!handle_key(&mut undecided, &runtime, press(KeyCode::Char('a'))).await);
    assert!(
        transcript(&undecided).contains("no live approval to decide"),
        "an absent live approval is refused, never invented"
    );
    assert_eq!(undecided.request_counter, 0);

    let mut front = awaiting_approval(&run, "c1-0");
    front.focus = Focus::ApprovalCard;
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('d'))).await);
    assert_eq!(front.request_counter, 1);
    assert!(transcript(&front).contains("decision reply"));
    assert!(front.live_approval.is_none());
    assert!(front.state.pending_approval().is_none());
    assert_eq!(
        front.focus,
        Focus::Composer,
        "the spent card hands the keyboard back to the composer"
    );
}
#[test]
fn approval_arrival_takes_focus_without_tab() {
    let run = run_id("run-autofocus");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    assert_eq!(front.focus, Focus::Composer);
    assert!(!front.apply_events(vec![started(&run, 0)]));
    assert_eq!(
        front.focus,
        Focus::Composer,
        "plain output never steals focus"
    );
    assert!(!front.apply_events(vec![approval(&run, 1, "c1-0")]));
    assert_eq!(
        front.focus,
        Focus::ApprovalCard,
        "a newly arrived approval takes focus so its keys work at once"
    );
    // The user deliberately moves away; later traffic must not yank
    // focus back to a card they already know about.
    front.focus = Focus::Viewport;
    assert!(!front.apply_events(vec![text(&run, 2, "later")]));
    assert_eq!(front.focus, Focus::Viewport);
    // A terminal outcome returns focus for the next task.
    assert!(front.apply_events(vec![finished(&run, 3)]));
    assert_eq!(front.focus, Focus::Composer);
}
#[tokio::test]
async fn ctrl_c_clears_the_draft_before_cancelling_or_quitting() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.state.composer_type('h');
    front.state.composer_type('i');

    // First press clears the draft: no quit, no runtime command.
    assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
    assert_eq!(front.state.composer(), "");
    assert_eq!(front.request_counter, 0, "clearing issues no command");

    // Second press, with an empty draft and nothing live, quits.
    assert!(!front.state.can_cancel());
    assert!(handle_key(&mut front, &runtime, ctrl('c')).await);

    // While streaming, a draft is still cleared first; the run survives
    // until the next press cancels it.
    let run = run_id("run-cancel-after-clear");
    let mut live = Frontend::new(session());
    live.merger.adopt(&run);
    live.apply_events(vec![started(&run, 0)]);
    live.state.composer_type('x');
    assert!(!handle_key(&mut live, &runtime, ctrl('c')).await);
    assert_eq!(live.state.composer(), "");
    assert_eq!(live.request_counter, 0, "clearing does not cancel");
    assert!(!handle_key(&mut live, &runtime, ctrl('c')).await);
    assert_eq!(live.request_counter, 1, "the second press cancels");
}
#[tokio::test]
async fn ctrl_c_cancels_the_live_run_through_the_runtime() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-cancel-topup");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    front.apply_events(vec![started(&run, 0)]);
    assert!(front.state.can_cancel(), "output is streaming");

    assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
    assert_eq!(front.request_counter, 1);
    assert!(
        transcript(&front).contains("cancel reply"),
        "the cancel reply is surfaced"
    );
}
#[test]
fn a_state_rejection_is_counted_and_surfaced_once() {
    let mut front = Frontend::new(session());
    let stale = run_id("run-unowned");
    front.merger.adopt(&stale);
    // The merger admits the event for the adopted run, but presentation
    // state owns no run, so it rejects the very same event.
    assert!(!front.apply_events(vec![text(&stale, 0, "unowned")]));
    assert_eq!(front.state_rejected, 1);
    assert_eq!(front.state.last_seq(), None, "no state was mutated");

    front.report_merger();
    let first = transcript(&front);
    assert!(
        first.contains("1 event(s) rejected by presentation state"),
        "the rejection is surfaced explicitly"
    );
    front.report_merger();
    assert_eq!(
        transcript(&front)
            .matches("rejected by presentation state")
            .count(),
        1,
        "the count is reported once, not on every tick"
    );
    assert!(front.state_rejected_reported);
}
#[tokio::test]
async fn closed_control_waits_for_delayed_data_terminal() {
    let (data_tx, mut data_rx) = mpsc::channel::<RunEvent>(1);
    let (control_tx, mut control_rx) = mpsc::channel::<RunEvent>(1);
    drop(control_tx);
    // Keep presentation ticks out of this channel-closure assertion.
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(3600),
        TICK,
    );

    let run = run_id("delayed-data-terminal");
    let mut pending = Box::pin(next_loop_step(&mut interval, &mut data_rx, &mut control_rx));
    let is_pending = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(pending.as_mut(), cx).is_pending())
    })
    .await;
    assert!(
        is_pending,
        "closed control alone must not complete the wait"
    );
    drop(pending);
    data_tx
        .send(finished(&run, 0))
        .await
        .expect("receiver open");
    assert!(matches!(
        next_loop_step(&mut interval, &mut data_rx, &mut control_rx).await,
        LoopStep::Event(_)
    ));
}
#[tokio::test]
async fn reconcile_waits_for_terminal_after_either_channel_closes() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    for close_data in [true, false] {
        let (run, mut front) = adopted_orphan();
        let (data_tx, data_rx) = mpsc::channel(4);
        let (control_tx, control_rx) = mpsc::channel(4);
        let mut streams = EventStreams {
            data: data_rx,
            control: control_rx,
        };
        let sender = if close_data {
            drop(data_tx);
            control_tx
        } else {
            drop(control_tx);
            data_tx
        };
        let send = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            sender.send(finished(&run, 0)).await.expect("receiver open");
        });
        assert!(
            !tokio::time::timeout(
                Duration::from_secs(2),
                reconcile_after_stop(&runtime, &mut streams, &mut front, "quit")
            )
            .await
            .expect("bounded wait")
        );
        send.await.expect("sender task");
        assert!(front.merger.is_finalized());
    }
}
#[tokio::test]
async fn interactive_loop_ends_at_once_when_both_channels_close() {
    let (runtime, _) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-loop-closed");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    let mut sessions = registry_with("s1", front, runtime, closed_streams());
    let mut gate = RefreshGate::m0_test();
    let mut interval = interval();
    let mut terminal = fixed_terminal();

    let error = interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval)
        .await
        .expect_err("a missing terminal outcome must not be reported as success");
    assert!(error.to_string().contains("completeness is unknown"));
    let front = &sessions.active().front;
    assert_eq!(front.merger.active_run(), Some(&run));
    assert_eq!(front.state.last_seq(), None, "no event was applied");
}
#[tokio::test]
async fn interactive_loop_applies_terminal_and_ends_only_on_close() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let run = run_id("run-loop-event");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    let (data_tx, data_rx) = mpsc::channel::<RunEvent>(4);
    let (control_tx, control_rx) = mpsc::channel::<RunEvent>(4);
    data_tx.try_send(started(&run, 0)).expect("capacity");
    data_tx.try_send(finished(&run, 1)).expect("capacity");
    // Both senders are dropped up front: whatever the channel race
    // yields (event first or close first), the close path drains the
    // queued events before exiting, so both are always applied.
    drop(data_tx);
    drop(control_tx);
    let mut sessions = registry_with(
        "s1",
        front,
        runtime,
        EventStreams {
            data: data_rx,
            control: control_rx,
        },
    );
    let mut gate = RefreshGate::m0_test();
    let mut interval = interval();
    let mut terminal = fixed_terminal();

    // The terminal outcome is applied and presented, but the loop no
    // longer ends on it: only the channel close ends the loop.
    interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval)
        .await
        .expect("the loop ends on close after applying the terminal outcome");
    let front = &sessions.active().front;
    assert_eq!(front.state.last_seq(), Some(1), "both events were applied");
    assert!(front.state.is_finished(), "the outcome was presented");
    assert!(
        transcript(front).contains(&format!("run {} started", run.as_str())),
        "the applied event is presented"
    );
}
#[tokio::test]
async fn two_demo_runs_each_replay_the_script_and_complete() {
    let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    let mut interval = interval();
    let mut first_run = None;
    for task in [DEMO_INPUT, "second demo task"] {
        let submit = submit_command(
            front.next_request(),
            front.session.clone(),
            task,
            DEMO_PROFILE,
            false,
        )
        .expect("valid submit builds");
        let reply = runtime.handle(submit).await;
        assert_eq!(
            reply.reply(),
            CommandReply::Accepted,
            "each demo task is accepted, even after a previous run"
        );
        assert!(settle_submit(&mut front, task, &reply, false));
        drain_until_settled(&mut front, &mut streams, &mut interval).await;
        let (run, notice) = front
            .live_approval
            .clone()
            .expect("the scripted mutation awaits a grant");
        if let Some(first) = &first_run {
            assert_ne!(&run, first, "the second task mints a fresh run identity");
        }
        first_run = Some(run.clone());
        let command = approve_notice_command(front.next_request(), &run, &notice);
        let decision = runtime.handle(command).await;
        assert_eq!(decision.reply(), CommandReply::Accepted);
        front.state.resolve_approval();
        front.live_approval = None;
        drain_until_settled(&mut front, &mut streams, &mut interval).await;
        assert!(front.merger.is_finalized(), "the run finalized");
        assert!(
            transcript(&front).contains("finished: Completed"),
            "the granted demo run completes instead of exhausting its script"
        );
    }
}
#[test]
fn draw_renders_a_frame_without_querying_a_terminal_size() {
    let run = run_id("run-draw");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    front.apply_events(vec![
        started(&run, 0),
        text(&run, 1, "hello"),
        finished(&run, 2),
    ]);
    front.focus = Focus::Viewport;
    let mut terminal = fixed_terminal();

    draw(&mut terminal, &mut front).expect("the frame renders");
    assert!(front.state.is_finished());
}
#[test]
fn file_suggestions_are_relative_bounded_and_do_not_read_files() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("nxa-tui-paths-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(root.join("src")).expect("create fixture directory");
    std::fs::write(root.join("src/main.rs"), "secret file contents").expect("create fixture file");
    std::fs::create_dir_all(root.join("target/generated"))
        .expect("create excluded generated directory");

    let matches = find_project_paths(&root, "src/mai");
    assert_eq!(matches, vec!["src/main.rs"]);
    assert!(find_project_paths(&root, "target/").is_empty());
    let mut state = AppState::new();
    state.composer_type('@');
    state.set_project_dir(root.to_string_lossy().into_owned());
    let (start, end, query) = state.composer_at_token().expect("@ token recognized");
    assert_eq!(query, "");
    state.complete_composer_token(start, end, &matches[0]);
    assert_eq!(state.composer(), "@src/main.rs");
    assert!(!state.composer().contains("secret file contents"));

    std::fs::remove_dir_all(root).expect("remove owned fixture tree");
}
