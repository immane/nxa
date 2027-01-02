use super::*;

#[cfg(unix)]
#[test]
fn sessions_share_process_local_mutation_ownership() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "nxa-stdio-ownership-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let workspace = std::fs::canonicalize(&workspace).unwrap();
    std::fs::write(workspace.join("front.txt"), "before").unwrap();
    std::fs::write(workspace.join("back.txt"), "before").unwrap();
    let base = root.join("base.json");
    std::fs::write(&base, br#"{"revision":1}"#).unwrap();
    let options = Options {
        config: Some(
            root.join("missing-config.json")
                .to_string_lossy()
                .into_owned(),
        ),
        base_config: Some(base),
        tools_root: Some(workspace.clone()),
        scripted_provider: true,
        ..Options::default()
    };
    let loaded = load_configuration(&options).expect("test configuration loads");
    let shared = Shared::new(loaded, &options, None, None, false);
    let first = match shared
        .session_plan(
            SessionId::new("sess-ownership-first").expect("test session id"),
            false,
            None,
            false,
            false,
        )
        .build()
    {
        Ok(session) => session,
        Err(failure) => panic!("first session builds: {}", failure.message),
    };
    let second = match shared
        .session_plan(
            SessionId::new("sess-ownership-second").expect("test session id"),
            false,
            None,
            false,
            false,
        )
        .build()
    {
        Ok(session) => session,
        Err(failure) => panic!("second session builds: {}", failure.message),
    };
    let owner = nxa_tools::EditProject::bind(&workspace, shared.mutation_ownership.clone())
        .expect("owner binds to the shared table");
    let helper_context = nxa_core::ToolContext::new(
        4096,
        Duration::ZERO,
        false,
        nxa_core::ApprovedScope::new("helper:patch").expect("helper scope"),
    )
    .expect("helper context");
    let (_, lease) = owner
        .prepare(&["front.txt"], &helper_context)
        .expect("lease prepares");
    lease
        .activate(Instant::now() + Duration::from_secs(5))
        .expect("held claim activates");

    let invoke = |session: &BuiltSession, file: &str, content: &str, cancelled: bool| {
        let tool = session
            .tools
            .iter()
            .find(|tool| tool.port().describe().id().name() == "host_write")
            .expect("host_write tool");
        let target = workspace.join(file);
        let scope = format!("path:{}", target.display());
        let context = nxa_core::ToolContext::new(
            4096,
            Duration::ZERO,
            cancelled,
            nxa_core::ApprovedScope::new(scope).expect("path scope"),
        )
        .expect("tool context");
        let call = nxa_core::ToolCall::new(
            RunId::new("run-ownership").unwrap(),
            nxa_core::TurnId::new("turn-ownership").unwrap(),
            nxa_core::CallId::new("call-ownership").unwrap(),
            ToolId::new("host_write", M0_REVISION).unwrap(),
            nxa_core::NormalizedArgs::new(json!({"path": file, "content": content}).to_string())
                .unwrap(),
        );
        tool.port().execute(&call, &context)
    };

    // The held lease belongs to the same process-local table used by both
    // independently assembled sessions.
    for session in [&first, &second] {
        let outcome = invoke(session, "front.txt", "blocked", false);
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
    }
    assert_eq!(
        std::fs::read_to_string(workspace.join("front.txt")).unwrap(),
        "before"
    );

    // A disjoint target remains available while the claim is held.
    let disjoint = invoke(&second, "back.txt", "back-session", false);
    assert_eq!(disjoint.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        std::fs::read_to_string(workspace.join("back.txt")).unwrap(),
        "back-session"
    );

    // A cancelled call neither writes nor leaves a claim behind.
    let cancelled = invoke(&second, "cancelled.txt", "never", true);
    assert_eq!(cancelled.status(), ExecutionStatus::Cancelled);
    assert!(!workspace.join("cancelled.txt").exists());
    let reused = invoke(&second, "cancelled.txt", "reused", false);
    assert_eq!(reused.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        std::fs::read_to_string(workspace.join("cancelled.txt")).unwrap(),
        "reused"
    );

    // Revoking the holder releases the entry for both sessions.
    lease.revoke();
    let after_drain = invoke(&first, "front.txt", "first-after-drain", false);
    assert_eq!(after_drain.status(), ExecutionStatus::Succeeded);
    let second_after_drain = invoke(&second, "front.txt", "second-after-drain", false);
    assert_eq!(second_after_drain.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        std::fs::read_to_string(workspace.join("front.txt")).unwrap(),
        "second-after-drain"
    );
}

/// The control channel is drained with priority. A `Stop` queued behind a
/// terminal event must not cause the writer to exit before writing the
/// already-queued data frame.
#[test]
fn queued_data_is_written_before_a_control_stop() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("test runtime builds");
    runtime.block_on(async {
        let (control_tx, mut control) = mpsc::channel::<WriterMsg>(4);
        let (data_tx, mut data) = mpsc::channel::<WriterMsg>(4);
        let terminal = json!({"kind": "event", "seq": 7, "payload": {"type": "run-finished"}});
        data_tx
            .send(WriterMsg::Frame(terminal))
            .await
            .expect("data queue accepts the terminal");
        // Both channels are ready when the writer first polls; the biased
        // select prefers control, so `Stop` must still flush `data`.
        control_tx
            .send(WriterMsg::Stop)
            .await
            .expect("control queue accepts stop");
        let writing = Mutex::new(None);
        let mut output = Vec::new();
        write_stdout(&mut control, &mut data, &writing, &mut output)
            .await
            .expect("writer succeeds");
        let text = String::from_utf8(output).expect("frames are UTF-8");
        assert!(
            text.contains("\"seq\":7") && text.contains("run-finished"),
            "queued terminal must be written before the writer stops: {text:?}"
        );
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn workspace_onboarding_intent_requires_the_explicit_tui_value() {
    use std::ffi::OsStr;

    assert_eq!(parse_tui_workspace_onboarding(None), Ok(false));
    assert_eq!(
        parse_tui_workspace_onboarding(Some(OsStr::new("1"))),
        Ok(true)
    );
    for invalid in ["", "0", "true", "shared", " 1", "1 "] {
        assert_eq!(
            parse_tui_workspace_onboarding(Some(OsStr::new(invalid))),
            Err("invalid TUI workspace onboarding intent"),
            "value {invalid:?}"
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn onboarding_requires_interactive_intent_and_a_source() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "nxa-stdio-onboard-test-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let catalog = root.join("projects.json");
    let store = root.join("sessions");
    let local_store = root.join("local-sessions");
    let source = || {
        nxa_session::SharedHistorySource::scoped(
            Some(store.clone()),
            Some(&workspace),
            Some(catalog.clone()),
            None,
        )
    };

    let refused = open_workspace_history(Some(&store), Some(source()), false, None);
    assert!(refused.is_err());
    assert!(
        !catalog.exists(),
        "a direct Headless start never registers a project"
    );

    let local = open_workspace_history(Some(&local_store), None, true, None).unwrap();
    assert!(
        !local.added,
        "a launch without a shared source registers nothing"
    );
    assert!(!catalog.exists());
    drop(local);

    let first = open_workspace_history(Some(&store), Some(source()), true, None).unwrap();
    assert!(
        first.added,
        "the TUI launch registers a fresh workspace once"
    );
    assert!(catalog.exists());
    drop(first);
    let second = open_workspace_history(Some(&store), Some(source()), true, None).unwrap();
    assert!(!second.added, "reopening reuses the existing catalog entry");
    drop(second);
    let _ = std::fs::remove_dir_all(root);
}

struct TestRoot(PathBuf);

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn test_shared_with_config(
    config: Option<Value>,
) -> (Arc<Shared>, mpsc::Receiver<WriterMsg>, TestRoot) {
    static NEXT_TEST: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "nxa-stdio-session-{}-{}",
        std::process::id(),
        NEXT_TEST.fetch_add(1, Ordering::SeqCst)
    ));
    let cleanup = TestRoot(root.clone());
    std::fs::create_dir_all(&root).unwrap();
    let base = root.join("base.json");
    std::fs::write(&base, br#"{"revision":1}"#).unwrap();
    let config = match config {
        Some(document) => {
            let path = root.join("config.json");
            std::fs::write(
                &path,
                serde_json::to_vec(&document).expect("config encodes"),
            )
            .expect("config writes");
            std::fs::write(root.join("credentials.json"), br#"{"mock":"test-key"}"#)
                .expect("credentials write");
            Some(path.to_string_lossy().into_owned())
        }
        None => Some(
            root.join("missing-config.json")
                .to_string_lossy()
                .into_owned(),
        ),
    };
    let options = Options {
        config,
        base_config: Some(base),
        scripted_provider: true,
        ..Options::default()
    };
    let loaded = load_configuration(&options).expect("test configuration loads");
    let shared = Shared::new(loaded, &options, None, None, false);
    let (data, receiver) = mpsc::channel(64);
    shared
        .forwarder_data
        .set(data)
        .expect("forwarder channel installs");
    (Arc::new(shared), receiver, cleanup)
}

fn test_shared() -> (Arc<Shared>, mpsc::Receiver<WriterMsg>) {
    let (shared, receiver, cleanup) = test_shared_with_config(None);
    drop(cleanup);
    (shared, receiver)
}

async fn create_test_session(shared: &Arc<Shared>) -> SessionId {
    let reply = create_session(shared, "create-test", None, None, false).await;
    assert_eq!(reply["reply"], "accepted", "{reply:?}");
    let id = reply["result"]["session"].as_str().expect("session id");
    SessionId::new(id).expect("valid session id")
}

async fn cancel_and_wait(shared: &Arc<Shared>, session: &SessionId, run: &str) {
    let entry = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .get(session)
        .cloned()
        .expect("session remains open");
    let response = entry
        .runtime
        .cancel(CancelCommand {
            request: RequestId::new("req-test-cancel").expect("request id"),
            run: RunId::new(run).expect("run id"),
        })
        .await;
    assert_eq!(response.reply(), CommandReply::Accepted);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let notified = shared.active.notify.notified();
            if shared.active.snapshot().is_empty() {
                break;
            }
            notified.await;
        }
    })
    .await
    .expect("cancelled run reaches its terminal");
}

#[test]
fn active_retention_is_bounded_and_tracks_both_terminal_orders() {
    let active = ActiveState::new();
    let session = SessionId::new("sess-retention").expect("session id");
    let normal = RunId::new("run-normal").expect("run id");
    active.begin_admission(&session);
    assert!(!active.register(session.clone(), normal.clone()));
    active.finish(&session, &normal);
    {
        let inner = active.inner.lock().expect("active state lockable");
        assert!(inner.active.is_empty());
        assert!(inner.pending.is_empty());
    }

    let early = RunId::new("run-early").expect("run id");
    active.begin_admission(&session);
    active.finish(&session, &early);
    {
        let inner = active.inner.lock().expect("active state lockable");
        assert_eq!(inner.pending, [(session.clone(), Some(early.clone()))]);
    }
    assert!(active.register(session.clone(), early));
    assert!(active.snapshot().is_empty());
    {
        let inner = active.inner.lock().expect("active state lockable");
        assert!(inner.active.is_empty());
        assert!(inner.pending.is_empty());
    }

    // A terminal outside an admission cannot ever be registered.
    let stale = RunId::new("run-stale").expect("run id");
    active.finish(&session, &stale);
    assert!(
        active
            .inner
            .lock()
            .expect("active state lockable")
            .pending
            .is_empty()
    );

    // An abandoned admission clears its early terminal.
    let abandoned = RunId::new("run-abandoned").expect("run id");
    active.begin_admission(&session);
    active.finish(&session, &abandoned);
    assert_eq!(
        active
            .inner
            .lock()
            .expect("active state lockable")
            .pending
            .len(),
        1
    );
    active.abandon_admission(&session);
    assert!(
        active
            .inner
            .lock()
            .expect("active state lockable")
            .pending
            .is_empty()
    );
}

#[test]
fn many_sequential_runs_keep_retained_terminal_ids_bounded() {
    let active = ActiveState::new();
    let session = SessionId::new("sess-many").expect("session id");
    let mut high_water = 0usize;
    for index in 0..10_000u32 {
        let run = RunId::new(format!("run-{index}")).expect("run id");
        active.begin_admission(&session);
        if index % 2 == 0 {
            assert!(!active.register(session.clone(), run.clone()));
            assert_eq!(active.snapshot().len(), 1);
            assert!(
                active
                    .inner
                    .lock()
                    .expect("active state lockable")
                    .pending
                    .is_empty()
            );
            active.finish(&session, &run);
        } else {
            active.finish(&session, &run);
            let pending_len = active
                .inner
                .lock()
                .expect("active state lockable")
                .pending
                .len();
            high_water = high_water.max(pending_len);
            assert!(active.register(session.clone(), run.clone()));
        }
        let inner = active.inner.lock().expect("active state lockable");
        assert!(inner.active.is_empty());
        assert!(inner.pending.is_empty());
    }
    assert!(
        high_water <= 1,
        "at most one early terminal can await one admission: {high_water}"
    );
}

#[test]
fn free_selection_needs_no_configured_model_or_credential() {
    let model = "free/Vireonix/auto";
    let prepared = prepare_live_run(
        &UserConfig::default_config(),
        None,
        None,
        &ProviderSettings::default(),
        &nxa_config::SettingsProfile::Tui.default_limits(),
        model,
    )
    .expect("reviewed Free selection prepares offline");
    assert_eq!(prepared.parent.active_model, model);
    assert!(prepared.discovery.is_none());
}

fn prepared_live_run(model: &str) -> PreparedRun {
    let adapter = OpenAiProvider::new(
        "http://127.0.0.1:1/v1",
        nxa_config::CredentialRef::EnvVar {
            var: "NXA_TEST_KEY".to_owned(),
        },
        model,
    )
    .expect("test adapter builds");
    PreparedRun {
        adapter: Arc::new(adapter),
        settings: ContextManagementSettings::default(),
        discovery: None,
        protocol: ProtocolKind::ChatCompletions,
        parent: ParentSelection {
            config: UserConfig::default_config(),
            config_path: None,
            provider_settings: ProviderSettings::default(),
            active_model: model.to_owned(),
        },
    }
}

#[test]
fn early_terminal_before_live_accept_is_cleared_by_admission_release() {
    let live = LiveRunProvider::new(Vec::new());
    let run = RunId::new("run-cancelled-before-provider").expect("run id");
    assert!(live.prepare(prepared_live_run("model-a")));
    live.release(&run);
    {
        let state = live.state.lock().expect("live provider lockable");
        assert!(
            state.pending.is_some(),
            "an early terminal cannot identify the unconsumed binding"
        );
        assert!(state.pending_run.is_none());
    }
    live.accept(&run);
    live.release(&run);
    {
        let state = live.state.lock().expect("live provider lockable");
        assert!(state.pending.is_none());
        assert!(state.pending_run.is_none());
        assert!(state.parents.is_empty());
        assert!(state.active.is_empty());
    }

    let next = RunId::new("run-next").expect("run id");
    assert!(live.prepare(prepared_live_run("model-b")));
    live.accept(&next);
    live.release(&run);
    assert!(live.adapter_for_run(&next).is_some());
    let state = live.state.lock().expect("live provider lockable");
    assert!(state.pending.is_none());
    assert!(state.pending_run.is_none());
    assert!(state.parents.contains_key(&next));
    assert!(state.active.contains_key(&next));
}

#[test]
fn old_run_late_terminal_does_not_clear_a_new_live_binding() {
    for release_after_new_accept in [false, true] {
        let live = LiveRunProvider::new(Vec::new());
        let old = RunId::new("run-old").expect("run id");
        assert!(live.prepare(prepared_live_run("model-old")));
        live.accept(&old);
        assert!(live.adapter_for_run(&old).is_some());

        let new = RunId::new("run-new").expect("run id");
        assert!(live.prepare(prepared_live_run("model-new")));
        if release_after_new_accept {
            live.accept(&new);
        }
        live.release(&old);
        {
            let state = live.state.lock().expect("live provider lockable");
            assert!(state.pending.is_some(), "new pending binding survives");
            assert!(!state.parents.contains_key(&old));
            assert!(!state.active.contains_key(&old));
            if release_after_new_accept {
                assert_eq!(state.pending_run.as_ref(), Some(&new));
                assert!(state.parents.contains_key(&new));
            } else {
                assert!(state.pending_run.is_none());
            }
        }
        if !release_after_new_accept {
            live.accept(&new);
        }
        assert!(live.adapter_for_run(&new).is_some());
        let state = live.state.lock().expect("live provider lockable");
        assert!(state.pending.is_none());
        assert!(state.parents.contains_key(&new));
        assert!(state.active.contains_key(&new));
    }
}

#[test]
fn accepted_run_terminal_before_adapter_consumption_clears_pending() {
    let live = LiveRunProvider::new(Vec::new());
    let run = RunId::new("run-accepted-cancel").expect("run id");
    assert!(live.prepare(prepared_live_run("model-a")));
    live.accept(&run);
    live.release(&run);
    let state = live.state.lock().expect("live provider lockable");
    assert!(state.pending.is_none());
    assert!(state.pending_run.is_none());
    assert!(state.parents.is_empty());
    assert!(state.active.is_empty());
}

#[test]
fn close_and_submit_serialize_on_the_session_entry() {
    use std::future::Future;
    use std::task::{Context, Waker};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("test runtime builds");
    runtime.block_on(async {
        for submit_first in [true, false] {
            let (shared, mut data) = test_shared();
            let drain = tokio::spawn(async move { while data.recv().await.is_some() {} });
            let session = create_test_session(&shared).await;
            let entry = shared
                .sessions
                .lock()
                .expect("sessions lockable")
                .get(&session)
                .cloned()
                .expect("session entry");
            let held = Arc::clone(&entry.submit_lock).lock_owned().await;

            let close_fut = close_session(&shared, "close-1", &session);
            tokio::pin!(close_fut);
            let submit_fut = submit(
                &shared,
                "submit-1",
                SubmitCommand::new(
                    RequestId::new("req-submit-1").expect("request id"),
                    session.clone(),
                    "approval",
                    "default",
                )
                .expect("submit command"),
                None,
                None,
            );
            tokio::pin!(submit_fut);
            let mut context = Context::from_waker(Waker::noop());
            if submit_first {
                assert!(submit_fut.as_mut().poll(&mut context).is_pending());
                assert!(close_fut.as_mut().poll(&mut context).is_pending());
            } else {
                assert!(close_fut.as_mut().poll(&mut context).is_pending());
                assert!(submit_fut.as_mut().poll(&mut context).is_pending());
            }
            drop(held);
            let (submit_reply, close_reply) = tokio::join!(submit_fut, close_fut);
            if submit_first {
                assert_eq!(submit_reply["reply"], "accepted", "{submit_reply:?}");
                assert_eq!(close_reply["reply"], "rejected", "{close_reply:?}");
                assert_eq!(close_reply["error"]["code"], "run-active");
                assert!(
                    shared
                        .sessions
                        .lock()
                        .expect("sessions lockable")
                        .contains_key(&session)
                );
                let active = shared.active.snapshot();
                assert!(
                    active
                        .iter()
                        .any(|(active_session, _)| active_session == &session),
                    "accepted work remains owned by an open session: {active:?}"
                );
                let run = submit_reply["result"]["run"].as_str().expect("run id");
                cancel_and_wait(&shared, &session, run).await;
            } else {
                assert_eq!(close_reply["reply"], "accepted", "{close_reply:?}");
                assert_eq!(submit_reply["reply"], "stale", "{submit_reply:?}");
                assert!(
                    !shared
                        .sessions
                        .lock()
                        .expect("sessions lockable")
                        .contains_key(&session)
                );
                assert!(shared.active.snapshot().is_empty());
            }
            drain.abort();
        }
    });
}

#[test]
fn session_reservations_count_and_release_failed_slots() {
    let (shared, _data) = test_shared();
    let mut reservations = Vec::new();
    for _ in 0..MAX_SESSIONS {
        reservations.push(
            SessionReservation::reserve(&shared).expect("reservation fits the session limit"),
        );
    }
    assert_eq!(
        *shared.pending_creates.lock().expect("sessions lockable"),
        MAX_SESSIONS
    );
    assert!(
        SessionReservation::reserve(&shared).is_none(),
        "pending reservations count against the session limit"
    );
    reservations.pop();
    assert_eq!(
        *shared.pending_creates.lock().expect("sessions lockable"),
        MAX_SESSIONS - 1
    );
    let replacement =
        SessionReservation::reserve(&shared).expect("dropped reservation releases its slot");
    assert_eq!(
        *shared.pending_creates.lock().expect("sessions lockable"),
        MAX_SESSIONS
    );
    drop(replacement);
    drop(reservations);
    assert_eq!(
        *shared.pending_creates.lock().expect("sessions lockable"),
        0,
        "failed or abandoned reservations always release"
    );
    assert!(
        shared
            .sessions
            .lock()
            .expect("sessions lockable")
            .is_empty()
    );
}

#[test]
fn failed_session_assembly_releases_its_reservation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("test runtime builds");
    runtime.block_on(async {
        let (shared, _data) = test_shared();
        let failed = create_session(
            &shared,
            "failed-create",
            None,
            Some("forbidden-project".to_owned()),
            false,
        )
        .await;
        assert_eq!(failed["reply"], "rejected", "{failed:?}");
        assert_eq!(
            failed["error"]["code"], "session-create-failed",
            "{failed:?}"
        );
        assert_eq!(
            *shared.pending_creates.lock().expect("sessions lockable"),
            0
        );
        assert!(
            shared
                .sessions
                .lock()
                .expect("sessions lockable")
                .is_empty()
        );

        let created = create_session(&shared, "next-create", None, None, false).await;
        assert_eq!(created["reply"], "accepted", "{created:?}");
        assert_eq!(
            *shared.pending_creates.lock().expect("sessions lockable"),
            0
        );
        assert_eq!(shared.sessions.lock().expect("sessions lockable").len(), 1);
    });
}

// This fixture uses the Unix credentials.json store.
#[cfg(unix)]
#[test]
fn busy_live_pending_submit_does_not_admit_or_rebind_the_next_run() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("test runtime builds");
    runtime.block_on(async {
        let config = json!({
            "revision": 2,
            "providers": [{
                "id": "mock",
                "display_name": "Mock",
                "adapter": "direct",
                "protocol": "chat_completions",
                "endpoint": "http://127.0.0.1:1/v1",
                "credential": { "stored": "mock" },
                "default_model": "a-model"
            }],
            "models": [
                { "id": "model-a", "provider": "mock", "name": "a-model" },
                { "id": "model-b", "provider": "mock", "name": "b-model" }
            ]
        });
        let (shared, _data, _cleanup) = test_shared_with_config(Some(config));
        let created = create_session(
            &shared,
            "create-live",
            Some("model-a".to_owned()),
            None,
            false,
        )
        .await;
        assert_eq!(created["reply"], "accepted", "{created:?}");
        let session = SessionId::new(created["result"]["session"].as_str().expect("session id"))
            .expect("valid session id");
        let entry = shared
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(&session)
            .cloned()
            .expect("session entry");
        let live = Arc::clone(entry.live_provider.as_ref().expect("live provider"));
        let old = RunId::new("run-old-pending").expect("run id");
        assert!(live.prepare(prepared_live_run("model-a")));
        live.accept(&old);

        let command = SubmitCommand::new(
            RequestId::new("req-busy-submit").expect("request id"),
            session.clone(),
            "hello",
            "default",
        )
        .expect("submit command");
        let reply = submit(
            &shared,
            "submit-busy",
            command,
            None,
            Some("model-b".to_owned()),
        )
        .await;
        assert_eq!(reply["reply"], "busy", "{reply:?}");
        assert!(reply.get("result").is_none(), "{reply:?}");
        assert!(reply.get("error").is_none(), "{reply:?}");
        {
            let state = live.state.lock().expect("live provider lockable");
            assert_eq!(
                state
                    .pending
                    .as_ref()
                    .map(|pending| pending.parent.active_model.as_str()),
                Some("model-a"),
                "the old unconsumed binding must remain unchanged"
            );
            assert_eq!(state.pending_run.as_ref(), Some(&old));
            assert!(state.parents.contains_key(&old));
        }
        assert!(
            shared.active.snapshot().is_empty(),
            "busy submit must not admit a runtime run"
        );
        assert!(entry.last_run.lock().expect("last run lockable").is_none());

        // Once the first request consumes the pending adapter, an
        // overlapping submit must still leave the live protocol alone.
        live.release(&old);
        let mut responses = prepared_live_run("model-a");
        responses.protocol = ProtocolKind::OpenAiResponses;
        assert!(live.prepare(responses));
        live.accept(&old);
        assert!(live.adapter_for_run(&old).is_some());
        shared.active.begin_admission(&session);
        assert!(!shared.active.register(session.clone(), old.clone()));
        let command = SubmitCommand::new(
            RequestId::new("overlap").unwrap(),
            session.clone(),
            "hello",
            "default",
        )
        .unwrap();
        let reply = submit(&shared, "overlap", command, None, Some("model-b".into())).await;
        assert_eq!(reply["reply"], "busy");
        assert_eq!(live.adapter_identity(), "openai-responses-v1");
        shared.active.finish(&session, &old);
        live.release(&old);
        assert!(
            live.prepare(prepared_live_run("model-b")),
            "forwarding the old terminal releases the binding"
        );
    });
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_views_eligibility_requires_local_development_workspace() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "nxa-stdio-task-eligibility-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let base = root.join("base.json");
    std::fs::write(&base, br#"{"revision":1}"#).unwrap();
    let make = |edit: &dyn Fn(&mut Options)| {
        let mut options = Options {
            base_config: Some(base.clone()),
            tools_root: Some(workspace.clone()),
            ..Options::default()
        };
        edit(&mut options);
        let loaded = load_configuration(&options).expect("test configuration loads");
        Shared::new(loaded, &options, None, None, false)
    };
    assert!(task_views_eligible(&make(&|_: &mut Options| {})));
    assert!(!task_views_eligible(&make(&|options: &mut Options| {
        options.scripted_provider = true;
    })));
    assert!(!task_views_eligible(&make(&|options: &mut Options| {
        options.strict_tools = true;
    })));
    assert!(task_views_eligible(&make(&|options: &mut Options| {
        options.permission_mode = Some(PermissionMode::Development);
    })));
    assert!(!task_views_eligible(&make(&|options: &mut Options| {
        options.permission_mode = Some(PermissionMode::Strict);
    })));
    assert!(!task_views_eligible(&make(&|options: &mut Options| {
        options.permission_mode = Some(PermissionMode::Unrestricted);
    })));
    assert!(!task_views_eligible(&make(&|options: &mut Options| {
        options.execution = Some(ExecutionMode::Container);
    })));
    assert!(!task_views_eligible(&make(&|options: &mut Options| {
        options.tools_root = None;
    })));
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_inspect_validation_matches_the_client_contract() {
    for (action, task_id, stream, offset) in [
        ("list", None, None, 0),
        ("stop", Some("t1"), None, 0),
        ("output", Some("t1"), None, 0),
        ("output", Some("t1"), Some("stdout"), 0),
        ("output", Some("t1"), Some("stderr"), 64),
    ] {
        assert_eq!(
            validate_task_request(action, task_id, stream, offset),
            Ok(()),
            "{action}"
        );
    }
    for (action, task_id, stream, offset) in [
        ("list", Some("t1"), None, 0),
        ("list", None, Some("stdout"), 0),
        ("list", None, None, 1),
        ("stop", None, None, 0),
        ("stop", Some(""), None, 0),
        ("stop", Some("t1"), Some("stdout"), 0),
        ("stop", Some("t1"), None, 1),
        ("output", None, None, 0),
        ("output", Some("t1"), Some("bogus"), 0),
        ("wait", Some("t1"), None, 0),
        ("start", None, None, 0),
    ] {
        assert!(
            validate_task_request(action, task_id, stream, offset).is_err(),
            "{action} {task_id:?} {stream:?} {offset}"
        );
    }
    assert!(validate_task_request("stop", Some(&"t".repeat(129)), None, 0).is_err());
    assert!(validate_task_request("stop", Some(&"t".repeat(128)), None, 0).is_ok());
    assert!(validate_task_request("stop", Some("t\n1"), None, 0).is_err());
}

#[test]
fn permission_mode_flag_is_single_case_sensitive_and_unique() {
    let parse = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        parse_args(&args, false)
    };
    let options = parse(&[]).expect("defaults parse");
    assert!(options.permission_mode.is_none());
    for (value, expected) in [
        ("strict", PermissionMode::Strict),
        ("development", PermissionMode::Development),
        ("unrestricted", PermissionMode::Unrestricted),
    ] {
        let options = parse(&["--permission-mode", value]).expect("mode parses");
        assert_eq!(options.permission_mode, Some(expected));
    }
    for invalid in [
        vec!["--permission-mode"],
        vec!["--permission-mode", ""],
        vec!["--permission-mode", "Strict"],
        vec!["--permission-mode", "DEVELOPMENT"],
        vec!["--permission-mode", "auto"],
        vec!["--permission-mode", "strict", "--permission-mode", "strict"],
        vec![
            "--permission-mode",
            "strict",
            "--permission-mode",
            "development",
        ],
        vec!["--permission-mode", "--strict-tools"],
    ] {
        assert!(parse(&invalid).is_err(), "{invalid:?}");
    }
    let options = parse(&["--strict-tools", "--permission-mode", "strict"]).expect("strict agrees");
    assert!(options.strict_tools);
    assert_eq!(options.permission_mode, Some(PermissionMode::Strict));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn permission_mode_resolution_preserves_legacy_and_requires_local_tools() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "nxa-stdio-permission-modes-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let base = root.join("base.json");
    let overlay = root.join("overlay.json");
    let missing = root.join("missing-config.json");
    let make = |edit: &dyn Fn(&mut Options)| {
        let mut options = Options {
            config: Some(missing.to_string_lossy().into_owned()),
            base_config: Some(base.clone()),
            tools_root: Some(workspace.clone()),
            ..Options::default()
        };
        edit(&mut options);
        options
    };
    let shared_for = |options: &Options| {
        let loaded = load_configuration(options).expect("test configuration loads");
        Shared::new(loaded, options, None, None, false)
    };

    std::fs::write(&base, br#"{"revision":1}"#).unwrap();
    let options = make(&|_: &mut Options| {});
    let shared = shared_for(&options);
    assert_eq!(shared.permission_mode, Some(PermissionMode::Development));
    assert!(!shared.strict_tools);

    let options = make(&|options| options.strict_tools = true);
    let shared = shared_for(&options);
    assert_eq!(shared.permission_mode, Some(PermissionMode::Strict));
    assert!(shared.strict_tools);

    for (requested, expected) in [
        (PermissionMode::Strict, PermissionMode::Strict),
        (PermissionMode::Development, PermissionMode::Development),
        (PermissionMode::Unrestricted, PermissionMode::Unrestricted),
    ] {
        let options = make(&|options| options.permission_mode = Some(requested));
        let loaded = load_configuration(&options).expect("explicit mode loads");
        assert_eq!(loaded.settings().permission_mode(), Some(expected));
        let shared = Shared::new(loaded, &options, None, None, false);
        assert_eq!(shared.permission_mode, Some(expected));
        assert_eq!(shared.strict_tools, expected == PermissionMode::Strict);
    }

    let no_root = Options {
        config: Some(missing.to_string_lossy().into_owned()),
        base_config: Some(base.clone()),
        permission_mode: Some(PermissionMode::Development),
        ..Options::default()
    };
    assert!(load_configuration(&no_root).is_err());

    let offline = make(&|options| {
        options.permission_mode = Some(PermissionMode::Unrestricted);
        options.network_access = Some(false);
    });
    assert!(load_configuration(&offline).is_err());

    let conflict = make(&|options| {
        options.strict_tools = true;
        options.permission_mode = Some(PermissionMode::Development);
    });
    assert!(load_configuration(&conflict).is_err());

    let container = make(&|options| options.execution = Some(ExecutionMode::Container));
    let shared = shared_for(&container);
    assert_eq!(shared.permission_mode, None);

    let container_mode = make(&|options| {
        options.execution = Some(ExecutionMode::Container);
        options.permission_mode = Some(PermissionMode::Development);
    });
    assert!(load_configuration(&container_mode).is_err());

    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"tools":{"permission_mode":"development"}}}"#,
    )
    .unwrap();
    let options = make(&|options| options.strict_tools = true);
    assert!(load_configuration(&options).is_err());
    let options = make(&|_: &mut Options| {});
    assert_eq!(
        shared_for(&options).permission_mode,
        Some(PermissionMode::Development)
    );

    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
    )
    .unwrap();
    let options = make(&|_: &mut Options| {});
    let shared = shared_for(&options);
    assert_eq!(shared.permission_mode, Some(PermissionMode::Strict));
    assert!(shared.strict_tools);

    std::fs::write(
        &overlay,
        br#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
    )
    .unwrap();
    let options = make(&|options| options.config_overlays = vec![overlay.clone()]);
    let shared = shared_for(&options);
    assert_eq!(shared.permission_mode, Some(PermissionMode::Development));
    assert!(!shared.strict_tools);

    let options = make(&|options| {
        options.config_overlays = vec![overlay.clone()];
        options.permission_mode = Some(PermissionMode::Unrestricted);
    });
    assert!(load_configuration(&options).is_err());
}

#[test]
fn launch_execution_default_is_not_downgraded_and_disabled_tools_reject_explicit_mode() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "nxa-stdio-launch-defaults-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let base = root.join("base.json");
    let missing = root.join("missing-config.json");

    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .unwrap();
    let options = Options {
        config: Some(missing.to_string_lossy().into_owned()),
        base_config: Some(base.clone()),
        ..Options::default()
    };
    let loaded = load_configuration(&options).expect("launch default loads");
    assert_eq!(
        effective_execution(loaded.settings(), options.execution),
        ExecutionMode::Container
    );
    assert_eq!(
        effective_execution(loaded.settings(), Some(ExecutionMode::Local)),
        ExecutionMode::Local,
        "explicit CLI backend wins over the configured default"
    );
    let shared = Shared::new(loaded, &options, None, None, false);
    assert_eq!(shared.execution, ExecutionMode::Container);
    assert_eq!(shared.permission_mode, None);

    // Server-only launch defaults must not enable headless workspace tools
    // when no --tools-root supplies a workspace.
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"server_tools":"real"}}}"#,
    )
    .unwrap();
    let no_root_mode = Options {
        config: Some(missing.to_string_lossy().into_owned()),
        base_config: Some(base.clone()),
        permission_mode: Some(PermissionMode::Development),
        ..Options::default()
    };
    match load_configuration(&no_root_mode) {
        Err(BootstrapError::PermissionMode(message)) => {
            assert_eq!(message, "permission mode requires enabled local tools");
        }
        Err(other) => panic!("unexpected startup error: {other:?}"),
        Ok(_) => panic!("explicit mode must fail with disabled tools"),
    }

    // Explicit modes remain incompatible with configured Container
    // execution even when a root exists.
    let container_mode = Options {
        config: Some(missing.to_string_lossy().into_owned()),
        base_config: Some(base.clone()),
        tools_root: Some(workspace.clone()),
        permission_mode: Some(PermissionMode::Development),
        execution: None,
        ..Options::default()
    };
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .unwrap();
    match load_configuration(&container_mode) {
        Err(BootstrapError::PermissionMode(message)) => {
            assert_eq!(message, "permission mode requires enabled local tools");
        }
        Err(other) => panic!("unexpected startup error: {other:?}"),
        Ok(_) => panic!("explicit mode must fail with configured container execution"),
    }
}
