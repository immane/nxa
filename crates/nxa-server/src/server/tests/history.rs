use super::*;

#[cfg(unix)]
#[test]
fn indexed_sidebar_titles_follow_first_prompt_across_reopen_and_rewrite() {
    use nxa_core::{ModelContextItem, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore};
    use nxa_session::DirectorySessionStore;

    let directory = std::env::temp_dir().join(format!(
        "nxa-sidebar-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let root = directory.join("sessions");
    let session = SessionId::new("sess-web-sidebar").unwrap();
    let store = DirectorySessionStore::open_unified(&root).unwrap();
    let mut writer = store.for_project("project-1").unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                session.clone(),
                STORE_FORMAT_REVISION,
                0,
                Vec::new(),
                WEB_PROFILE,
            )
            .unwrap(),
        )
        .unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server.set_session_store(SessionStoreHandle::new(Box::new(store)));
    let title = |server: &Server| {
        let listed: Value = serde_json::from_slice(&server.saved_sessions().body).unwrap();
        listed["sessions"][0]["title"].clone()
    };
    assert_eq!(title(&server), "Saved session");
    writer
        .append_source_items(
            &session,
            &RunId::new("run-sidebar").unwrap(),
            &[
                ModelContextItem::user_text("第一条\n  消息").unwrap(),
                ModelContextItem::user_text("新".repeat(90)).unwrap(),
            ],
        )
        .unwrap();
    assert_eq!(title(&server), "第一条 消息");
    drop(writer);
    let reopened = DirectorySessionStore::open_unified(&root).unwrap();
    server.set_session_store(SessionStoreHandle::new(Box::new(reopened)));
    assert_eq!(title(&server), "第一条 消息");
    let other = DirectorySessionStore::open_unified(&root).unwrap();
    let preview = other.delete_records(&session, &[1], None).unwrap();
    other
        .delete_records(&session, &[1], preview["version"].as_str())
        .unwrap();
    assert_eq!(title(&server), format!("{}…", "新".repeat(80)));
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn saved_sessions_are_listed_restored_and_continue() {
    use nxa_core::{ModelContextItem, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore};

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "nxa-server-saved-sessions-{}-{nonce}",
        std::process::id()
    ));
    let session = SessionId::new("sess-web-persisted-1").unwrap();
    let run = RunId::new("run-persisted-1").unwrap();
    let store_root = directory.join("sessions");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
    let mut writer = store.for_project("default").unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                session.clone(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                WEB_PROFILE,
            )
            .unwrap(),
        )
        .unwrap();
    writer
        .append_source_items(
            &session,
            &run,
            &[
                ModelContextItem::user_text("persisted browser task").unwrap(),
                ModelContextItem::assistant_text("item-0", "persisted answer").unwrap(),
            ],
        )
        .unwrap();
    drop(writer);
    drop(store);

    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server.set_session_store(SessionStoreHandle::new(Box::new(
        nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap(),
    )));
    let listed: Value =
        serde_json::from_slice(&server.saved_sessions().body).expect("listing JSON");
    assert_eq!(listed["enabled"], true);
    assert_eq!(listed["sessions"][0]["session"], session.as_str());
    assert_eq!(listed["sessions"][0]["title"], "persisted browser task");

    let history: Value =
        serde_json::from_slice(&server.saved_history(session.as_str(), 0, 100).body)
            .expect("history JSON");
    assert_eq!(history["complete"], true);
    assert_eq!(history["items"][0]["kind"], "user");
    assert_eq!(history["items"][1]["text"], "persisted answer");
    let latest: Value = serde_json::from_slice(
        &server
            .saved_history_page(session.as_str(), 0, 1, Some(u64::MAX), false)
            .body,
    )
    .unwrap();
    assert_eq!(latest["last_sequence"], 2);
    assert_eq!(latest["items"][0]["sequence"], 2);
    assert_eq!(latest["next_before"], 2);
    let older: Value = serde_json::from_slice(
        &server
            .saved_history_page(session.as_str(), 0, 1, Some(2), true)
            .body,
    )
    .unwrap();
    assert_eq!(older["items"][0]["sequence"], 1);
    assert_eq!(older["complete"], true);

    let restored = match server.restore_session(session.as_str(), None, None, None, true) {
        Ok(restored) => restored,
        Err(error) => panic!(
            "saved session restores: HTTP {} {}",
            error.status(),
            error.message()
        ),
    };
    assert_eq!(restored, session.as_str());
    assert!(
        server
            .sessions
            .lock()
            .unwrap()
            .contains_key(session.as_str())
    );
    let server = Arc::new(server);
    let entry = server.sessions.lock().unwrap()[session.as_str()].clone();
    let reply = server
        .submit_run(&entry, &serde_json::json!({ "input": "continue" }))
        .unwrap();
    assert_eq!(reply.status, 201);
    assert_eq!(
        serde_json::from_slice::<Value>(&reply.body).unwrap()["reply"].as_str(),
        Some("accepted")
    );
    drop(entry);
    assert_eq!(server.delete_saved_session(session.as_str()).status, 409);
    assert_eq!(server.saved_history(session.as_str(), 0, 100).status, 200);
    drop(server);
    drop(executor);
    std::fs::remove_dir_all(directory).unwrap();
}
#[cfg(unix)]
#[test]
fn long_tool_history_restores_before_provider_window_discovery() {
    use nxa_core::{
        CallId, EffectState, Evidence, ExecutionStatus, M0_REVISION, ModelContextItem,
        NormalizedArgs, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore, ToolCall, ToolId,
        ToolOutcome, TurnId,
    };

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "nxa-server-restore-long-{}-{nonce}",
        std::process::id()
    ));
    let store_root = directory.join("store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
    let mut writer = store.for_project("default").unwrap();
    let session = SessionId::new("sess-web-long-history").unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                session.clone(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                WEB_PROFILE,
            )
            .unwrap(),
        )
        .unwrap();

    // Unknown effects pin these exchanges. Shrinking tool output cannot
    // bring them below the undetected-window budget: the arguments alone
    // exceed it and must be replayed exactly.
    let args = NormalizedArgs::new(
        serde_json::json!({ "path": "test.txt", "content": "x".repeat(10_000) }).to_string(),
    )
    .unwrap();
    assert!(120 * args.as_str().len() > nxa_core::MAX_CONVERSATION_BYTES);
    let mut items = vec![ModelContextItem::user_text("Make the requested edits").unwrap()];
    let run = RunId::new("run-long-history").unwrap();
    for index in 0..120 {
        let call = ToolCall::new(
            run.clone(),
            TurnId::new(format!("turn-{index}")).unwrap(),
            CallId::new(format!("call-{index}")).unwrap(),
            ToolId::new("host_write", M0_REVISION).unwrap(),
            args.clone(),
        );
        let item = format!("item-{index}");
        let reference = format!("ref-{index}");
        items.push(ModelContextItem::assistant_call(&item, &reference, call.clone()).unwrap());
        items.push(
            ModelContextItem::tool_result(
                call.call().clone(),
                item,
                reference,
                call.tool().clone(),
                ToolOutcome::new(
                    ExecutionStatus::Succeeded,
                    EffectState::Unknown,
                    Evidence::HostObserved,
                    "ok",
                    false,
                )
                .unwrap(),
            )
            .unwrap(),
        );
    }
    writer.append_source_items(&session, &run, &items).unwrap();
    drop(writer);

    let (mut server, _executor) = server_with_gated_config();
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new(
                "ollama-test",
                "Ollama test",
                AdapterKind::Direct,
                Some("http://127.0.0.1:11434/v1".into()),
                CredentialRef::stored("ollama-test").unwrap(),
                "fixture",
            )
            .unwrap(),
        )
        .unwrap();
    nxa_config::store_stored_credential_at(
        &directory.join("credentials.json"),
        "ollama-test",
        "test-placeholder",
    )
    .unwrap();
    server.set_config(config, Some(directory.join("config.json")));
    server.set_session_store(SessionStoreHandle::new(Box::new(store)));

    let restored = server.restore_session(session.as_str(), Some("ollama-test"), None, None, true);
    if let Some(entry) = server.session(session.as_str()) {
        let adapter = entry.discovery_adapter.lock().unwrap();
        let (settings, discovery) = adapter.as_ref().unwrap().context_management_for_run();
        assert!(settings.window.is_none() && discovery.is_some());
    }
    drop(server);
    std::fs::remove_dir_all(directory).unwrap();
    assert_eq!(
        restored.unwrap_or_else(|error| panic!("restore failed: {}", error.message())),
        session.as_str(),
    );
}
#[test]
fn idle_restore_rebinds_different_settings_but_refuses_a_streaming_session() {
    use nxa_core::{ModelContextItem, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore};

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "nxa-server-restore-rebind-{}-{nonce}",
        std::process::id()
    ));
    let workspace = directory.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let session = SessionId::new("sess-web-rebind-1").unwrap();
    let run = RunId::new("run-rebind-1").unwrap();
    let store_root = directory.join("store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
    let mut writer = store.for_project("default").unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                session.clone(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                WEB_PROFILE,
            )
            .unwrap(),
        )
        .unwrap();
    writer
        .append_source_items(
            &session,
            &run,
            &[ModelContextItem::user_text("saved task").unwrap()],
        )
        .unwrap();
    drop(writer);
    drop(store);

    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server.set_session_store(SessionStoreHandle::new(Box::new(
        nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap(),
    )));
    server
        .set_tools_mode(ToolsMode::Development {
            root: workspace.clone(),
        })
        .unwrap();
    let token = match server.restore_session(session.as_str(), None, None, None, true) {
        Ok(token) => token,
        Err(error) => panic!(
            "initial restore failed: HTTP {} {}",
            error.status(),
            error.message()
        ),
    };
    let first = server.sessions.lock().unwrap()[&token].clone();
    assert_eq!(first.provider, None);
    assert_eq!(first.project, None);

    // Repeating matching settings is a no-op, even with a live subscriber.
    *first.streaming.lock().unwrap() = true;
    assert_eq!(
        match server.restore_session(session.as_str(), None, None, None, true) {
            Ok(token) => token,
            Err(error) => panic!(
                "matching restore failed: HTTP {} {}",
                error.status(),
                error.message()
            ),
        },
        token
    );
    assert!(Arc::ptr_eq(
        &first,
        &server.sessions.lock().unwrap()[&token]
    ));

    // A live subscriber still blocks replacing the runtime's settings.
    let error = server
        .restore_session(session.as_str(), None, None, Some(DEFAULT_PROJECT_ID), true)
        .unwrap_err();
    assert_eq!(error.status(), 409);
    assert!(error.message().contains("active with different settings"));
    assert_eq!(server.delete_saved_session(&token).status, 409);
    *first.streaming.lock().unwrap() = false;
    // Mirrors the request path: only the map and the lookup's own Arc may
    // reference an idle runtime when it is replaced.
    drop(first);

    // Once idle, the differently-bound runtime is replaced under the same
    // saved identity; the reloaded history comes from the store.
    assert_eq!(
        match server.restore_session(session.as_str(), None, None, Some(DEFAULT_PROJECT_ID), true) {
            Ok(token) => token,
            Err(error) => panic!(
                "idle rebind failed: HTTP {} {}",
                error.status(),
                error.message()
            ),
        },
        token
    );
    let rebound = server.sessions.lock().unwrap()[&token].clone();
    // The immutable binding changed, so this is a rebuilt runtime under
    // the same saved identity rather than the reused entry.
    assert_eq!(rebound.provider, None);
    assert_eq!(rebound.project.as_deref(), Some(DEFAULT_PROJECT_ID));

    assert_eq!(server.delete_saved_session(&token).status, 409);
    drop(rebound);
    assert_eq!(server.delete_saved_session(&token).status, 200);
    assert!(server.session(&token).is_none());
    assert_eq!(server.saved_history(&token, 0, 100).status, 404);
    assert_eq!(
        server
            .restore_session(&token, None, None, None, true)
            .unwrap_err()
            .status(),
        404
    );
    drop(server);
    drop(executor);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn restore_lifecycle_gate_skips_already_open_and_gates_real_restores() {
    use nxa_core::hooks::{HookFailure, HookPoint, HookRegistration};
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "nxa-server-restore-lifecycle-{}-{nonce}",
        std::process::id()
    ));
    let session = SessionId::new("sess-web-restore-lifecycle").unwrap();
    let store_root = directory.join("store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
    let mut writer = store.for_project("default").unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                session.clone(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                WEB_PROFILE,
            )
            .unwrap(),
        )
        .unwrap();
    writer
        .append_source_items(
            &session,
            &RunId::new("run-restore-lifecycle").unwrap(),
            &[ModelContextItem::user_text("saved task").unwrap()],
        )
        .unwrap();
    drop(writer);
    drop(store);

    let (mut server, runtime) = server_with_gated_config();
    server.set_session_store(SessionStoreHandle::new(Box::new(
        nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap(),
    )));
    let token = server
        .restore_session(session.as_str(), None, None, None, true)
        .unwrap_or_else(|error| panic!("initial restore: {}", error.message()));
    assert_eq!(token, session.as_str());

    let calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = Arc::clone(&calls);
    let hook = SessionHook {
        registration: HookRegistration::with_default_timeout(
            "restore-gate",
            HookPoint::BeforeSessionRestore,
            true,
        )
        .unwrap(),
        invoke: Arc::new(move |_| {
            hook_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(HookFailure::Disconnected) })
        }),
    };
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    server.set_session_lifecycle(Arc::new(SessionLifecycle::new(vec![hook], tx).unwrap()));

    let first = server.sessions.lock().unwrap()[&token].clone();
    assert_eq!(
        server
            .restore_session(session.as_str(), None, None, None, true)
            .unwrap_or_else(|error| panic!("matching restore: {}", error.message())),
        token,
        "matching restore of a live session is not a new publication"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    *first.streaming.lock().unwrap() = true;
    let error = server
        .restore_session(session.as_str(), None, None, Some(DEFAULT_PROJECT_ID), true)
        .unwrap_err();
    assert_eq!(error.status(), 409);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    *first.streaming.lock().unwrap() = false;
    assert!(Arc::ptr_eq(
        &first,
        &server.sessions.lock().unwrap()[&token]
    ));
    drop(first);

    let error = server
        .restore_session(session.as_str(), None, None, Some(DEFAULT_PROJECT_ID), true)
        .unwrap_err();
    assert_eq!(error.status(), 403);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let retained = server.sessions.lock().unwrap().get(&token).cloned();
    assert!(
        retained
            .as_ref()
            .is_some_and(|entry| entry.project.is_none())
    );

    let error = server
        .restore_session("sess-missing-restore", None, None, None, true)
        .unwrap_err();
    assert_eq!(error.status(), 403);
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    drop(retained);
    drop(server);
    drop(runtime);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn session_identities_are_distinct_across_server_instances() {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let mut identities = std::collections::HashSet::new();
    for _ in 0..2 {
        let server = Server::scripted_for_tests(executor.handle().clone());
        for _ in 0..32 {
            let token = server.create_session().unwrap();
            assert!(SessionId::new(&token).is_ok());
            let suffix = token.strip_prefix("sess-web-").unwrap();
            assert_eq!(suffix.len(), 32);
            assert!(suffix.bytes().all(|byte| byte.is_ascii_hexdigit()));
            assert!(identities.insert(token), "session identity was reused");
        }
    }
}
#[test]
fn shared_session_store_retains_original_sources_from_every_server_runtime() {
    use nxa_core::{EventPayload, ModelContextItem, PersistenceState, RunOutcome, SessionStore};

    let directory = std::env::temp_dir().join(format!(
        "nxa-server-original-sources-{}",
        std::process::id()
    ));
    let store_root = directory.join("store");
    let mut expected = Vec::new();
    for inputs in [
        [
            "first original input\n  keep whitespace",
            "second original input",
        ],
        ["first input after restart", "second input after restart"],
    ] {
        // Reopen the same store in a fresh server/executor, as on restart.
        let store = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        let mut server = Server::scripted_for_tests(executor.handle().clone());
        server.set_session_store(SessionStoreHandle::new(Box::new(store)));
        for input in inputs {
            let token = server.create_session().unwrap();
            let session = server.sessions.lock().unwrap()[&token].clone();
            let runtime = session.runtime.lock().unwrap();
            let mut control = session.control.lock().unwrap();
            executor.block_on(async {
                let response = runtime
                    .submit(
                        SubmitCommand::new(
                            RequestId::new("request-original-sources").unwrap(),
                            session.session.clone(),
                            input,
                            WEB_PROFILE,
                        )
                        .unwrap(),
                    )
                    .await;
                assert_eq!(response.reply(), CommandReply::Accepted);
                let run = response.run().unwrap().clone();
                tokio::time::timeout(Duration::from_secs(10), async {
                    loop {
                        let event = control.recv().await.unwrap();
                        match event.payload() {
                            EventPayload::ApprovalRequired(notice) => {
                                let response = runtime
                                    .approve(ApproveCommand {
                                        request: RequestId::new("request-approve-original")
                                            .unwrap(),
                                        approval: notice.approval.clone(),
                                        run: run.clone(),
                                        call: notice.call.clone(),
                                    })
                                    .await;
                                assert_eq!(response.reply(), CommandReply::Accepted);
                            }
                            EventPayload::RunFinished(finished) => {
                                assert_eq!(finished.outcome(), RunOutcome::Completed);
                                assert_eq!(finished.persistence(), PersistenceState::Saved);
                                break;
                            }
                            _ => {}
                        }
                    }
                })
                .await
                .expect("demo run finishes");
            });
            expected.push((session.session.clone(), input));
        }
        drop(server);
        // Release all worker owners before opening the store again.
        drop(executor);
    }
    let identities: std::collections::HashSet<_> = expected.iter().map(|(id, _)| id).collect();
    assert_eq!(identities.len(), expected.len());
    let reopened = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
    for (session, input) in expected {
        let records = reopened.load_source_records(&session, 0, 100).unwrap();
        assert_eq!(
            records[0].item(),
            &ModelContextItem::user_text(input).unwrap()
        );
        assert!(
            records
                .iter()
                .any(|record| matches!(record.item(), ModelContextItem::ToolResult { .. }))
        );
        assert!(records.iter().any(|record| matches!(
            record.item(), ModelContextItem::AssistantText { text, .. } if text.as_str() == "done"
        )));
    }
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn command_reply_serializes_metadata_and_restored_identity_without_history() {
    let session = SessionId::new("session-listed").unwrap();
    let listed = nxa_core::CommandResponse::new(
        nxa_core::RequestId::new("request-list").unwrap(),
        nxa_core::CommandReply::Accepted,
        None,
    )
    .with_sessions(vec![nxa_core::SessionMetadata {
        session: session.clone(),
        logical_revision: 7,
    }]);
    let body: Value = serde_json::from_slice(&command_reply(listed).body).unwrap();
    assert_eq!(body["sessions"][0]["session"], "session-listed");
    assert_eq!(body["sessions"][0]["logical_revision"], 7);
    assert!(body.get("history").is_none());

    let restored = nxa_core::CommandResponse::new(
        nxa_core::RequestId::new("request-restore").unwrap(),
        nxa_core::CommandReply::Accepted,
        None,
    )
    .with_restored_session(session);
    let body: Value = serde_json::from_slice(&command_reply(restored).body).unwrap();
    assert_eq!(body["restored_session"], "session-listed");
    assert!(body.get("history").is_none());
}
#[test]
fn restore_routes_gate_before_reading_saved_identity() {
    use nxa_core::hooks::{HookFailure, HookPoint, HookRegistration};

    let (mut server, _runtime) = server_with_gated_config();
    let calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = Arc::clone(&calls);
    let hook = SessionHook {
        registration: HookRegistration::new(
            "restore",
            HookPoint::BeforeSessionRestore,
            true,
            5_000,
        )
        .unwrap(),
        invoke: Arc::new(move |_| {
            hook_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(HookFailure::Disconnected) })
        }),
    };
    server.set_session_lifecycle(Arc::new(
        SessionLifecycle::new(vec![hook], std::sync::mpsc::sync_channel(2).0).unwrap(),
    ));
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap().0;
    let request = Request {
        method: "POST".into(),
        path: "/sessions/sess-restore-gate/restore".into(),
        headers: HashMap::new(),
        body: b"{}".to_vec(),
    };
    let response = Arc::new(server)
        .route(&request, &mut stream)
        .expect("restore route response");
    assert_eq!(response.status, 403);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let (control, token) = {
        let control = Arc::new(nxa_extensions::control::ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(nxa_extensions::control::GrantSpec {
                principal: "planner".into(),
                installation: "a".repeat(64),
                generation: 1,
                project: "default".into(),
                models: vec!["m".into()],
                operations: std::collections::BTreeSet::from([
                    nxa_extensions::control::Operation::SessionRestore,
                ]),
                max_sessions: 1,
                max_runs: 1,
                expires_ms: 10_000,
            })
            .unwrap();
        (control, token)
    };
    let mut server = Server::scripted_for_tests(_runtime.handle().clone());
    server.set_config(gated_config(), None);
    let calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = Arc::clone(&calls);
    let hook = SessionHook {
        registration: HookRegistration::new(
            "restore",
            HookPoint::BeforeSessionRestore,
            true,
            5_000,
        )
        .unwrap(),
        invoke: Arc::new(move |_| {
            hook_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(HookFailure::Disconnected) })
        }),
    };
    server.set_session_lifecycle(Arc::new(
        SessionLifecycle::new(vec![hook], std::sync::mpsc::sync_channel(2).0).unwrap(),
    ));
    server.set_extension_control(Arc::clone(&control));
    let response = Arc::new(server).extension_route(
        &extension_test_request(
            "POST",
            "/extensions/v1/sessions/sess-restore-gate/restore",
            &token,
            Some("restore-gate"),
            r#"{"provider":"mock","model":"m"}"#,
        ),
        &control,
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "scoped restore must run the lifecycle gate before saved identity lookup"
    );
}
#[test]
fn scoped_restore_replay_returns_before_a_later_gate_denial() {
    use nxa_core::hooks::{HookFailure, HookOutcome, HookPoint, HookRegistration};
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore,
    };
    use std::sync::atomic::AtomicBool;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "nxa-server-scoped-replay-{}-{nonce}",
        std::process::id()
    ));
    let session = "sess-scoped-replay";
    let store_root = directory.join("store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
    let mut writer = store.for_project("default").unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(
                SessionId::new(session).unwrap(),
                STORE_FORMAT_REVISION,
                1,
                Vec::new(),
                WEB_PROFILE,
            )
            .unwrap(),
        )
        .unwrap();
    writer
        .append_source_items(
            &SessionId::new(session).unwrap(),
            &RunId::new("run-scoped-replay").unwrap(),
            &[ModelContextItem::user_text("saved task").unwrap()],
        )
        .unwrap();
    drop(writer);
    drop(store);

    let (mut server, _runtime) = server_with_gated_config();
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new_with_protocol(
                "mock",
                "Mock",
                AdapterKind::Direct,
                nxa_config::ProtocolKind::ChatCompletions,
                Some("http://127.0.0.1:1/v1".to_owned()),
                CredentialRef::env_var("HOME").expect("credential ref"),
                "mock-model",
            )
            .expect("provider"),
        )
        .expect("provider admits");
    config
        .add_model(ModelEntry::new("m", "mock", "mock-model").expect("model"))
        .expect("model admits");
    server.set_config(config, None);
    server
        .set_tools_mode(ToolsMode::RealFiles {
            root: directory.clone(),
        })
        .unwrap();
    server.set_session_store(SessionStoreHandle::new(Box::new(
        nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap(),
    )));
    let allowed = Arc::new(AtomicBool::new(true));
    let hook_allowed = Arc::clone(&allowed);
    let calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = Arc::clone(&calls);
    let hook = SessionHook {
        registration: HookRegistration::new(
            "restore",
            HookPoint::BeforeSessionRestore,
            true,
            5_000,
        )
        .unwrap(),
        invoke: Arc::new(move |_| {
            hook_calls.fetch_add(1, Ordering::SeqCst);
            let allowed = hook_allowed.load(Ordering::SeqCst);
            Box::pin(async move {
                if allowed {
                    Ok(HookOutcome::Continue)
                } else {
                    Err(HookFailure::Disconnected)
                }
            })
        }),
    };
    server.set_session_lifecycle(Arc::new(
        SessionLifecycle::new(vec![hook], std::sync::mpsc::sync_channel(2).0).unwrap(),
    ));
    let control = Arc::new(nxa_extensions::control::ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(nxa_extensions::control::GrantSpec {
            principal: "planner".into(),
            installation: "a".repeat(64),
            generation: 1,
            project: "default".into(),
            models: vec!["m".into()],
            operations: std::collections::BTreeSet::from([
                nxa_extensions::control::Operation::SessionRestore,
            ]),
            max_sessions: 1,
            max_runs: 1,
            expires_ms: 50_000,
        })
        .unwrap();
    server.set_extension_control(Arc::clone(&control));
    let server = Arc::new(server);
    let request = extension_test_request(
        "POST",
        &format!("/extensions/v1/sessions/{session}/restore"),
        &token,
        Some("restore-replay"),
        r#"{"provider":"mock","model":"m"}"#,
    );
    let first = server.extension_route(&request, &control);
    assert_eq!(
        first.status,
        200,
        "{}",
        String::from_utf8_lossy(&first.body)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    allowed.store(false, Ordering::SeqCst);
    let replay = server.extension_route(&request, &control);
    assert_eq!(
        replay.status,
        200,
        "{}",
        String::from_utf8_lossy(&replay.body)
    );
    assert_eq!(replay.body, first.body);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "replay must return before the fresh-dispatch lifecycle gate"
    );
    drop(server);
    drop(_runtime);
    let _ = std::fs::remove_dir_all(directory);
}
