use super::*;

#[test]
fn reduced_session_admission_counts_pending_reservations_and_releases_failures() {
    let (mut server, _runtime) = server_with_gated_config();
    server
        .set_server_settings(&ServerSettings {
            max_sessions: 2,
            ..Default::default()
        })
        .unwrap();
    server.create_session().unwrap();
    assert_eq!(
        server
            .create_session_with(None, Some("invalid"))
            .unwrap_err()
            .status(),
        400
    );
    assert_eq!(server.pending_sessions.load(Ordering::Acquire), 0);
    server.pending_sessions.store(1, Ordering::Release);
    assert_eq!(
        server.create_session_with(None, None).unwrap_err().status(),
        503
    );
    assert_eq!(server.sessions.lock().unwrap().len(), 1);
    server.pending_sessions.store(0, Ordering::Release);
    server.create_session().unwrap();
    assert_eq!(
        server.create_session_with(None, None).unwrap_err().status(),
        503
    );
    assert_eq!(server.sessions.lock().unwrap().len(), 2);
}
#[test]
fn submit_storage_failure_reports_recovery_error_without_minting_a_run() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "nxa-server-storage-refusal-{}-{nonce}",
        std::process::id()
    ));
    let store_root = directory.join("store");
    let store = nxa_session::DirectorySessionStore::open_unified(&store_root).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server.set_session_store(SessionStoreHandle::new(Box::new(store)));
    let token = server.create_session().unwrap();
    let entry = server.session(&token).unwrap();
    let server = Arc::new(server);
    // Fail this test's initial durable input write, before any model work.
    std::fs::remove_dir_all(&directory).unwrap();
    std::fs::write(&directory, "block storage directory").unwrap();
    let response = server
        .submit_run(&entry, &serde_json::json!({"input":"continue"}))
        .unwrap();
    assert_eq!(response.status, 503);
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(body["reply"], "rejected");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
    assert!(body.get("run").is_none());
    assert!(entry.last_run.lock().unwrap().is_none());
    assert!(server.run_models.lock().unwrap().is_empty());
    drop(entry);
    drop(server);
    drop(executor);
    std::fs::remove_file(directory).unwrap();
}
/// An unbound session records nothing, while a bound session records its
/// own model even when the request omits the selection fields.
#[test]
fn omitted_selection_uses_the_session_binding() {
    // `Response` has no `Debug`, so the outcome is matched rather than
    // unwrapped through `expect`.
    match resolve_selection(None, None, &submit_body(None, None)) {
        Ok(model) => assert_eq!(model, None, "the demo wiring names no model"),
        Err(response) => panic!("no selection is never refused: {}", response.status),
    }
    match resolve_selection(Some("gated"), Some("gated-fast"), &submit_body(None, None)) {
        Ok(model) => assert_eq!(model.as_deref(), Some("gated-fast")),
        Err(response) => panic!("omitted fields use the binding: {}", response.status),
    }
}
/// Unknown identities and an inconsistent pair are invalid input at
/// creation, which is a different status and remedy from not-ready: the
/// request itself must change, not the environment.
#[test]
fn unknown_or_inconsistent_creation_selections_are_invalid_input() {
    let (server, _runtime) = server_with_gated_config();
    for (provider, model) in [
        (Some("absent"), None),
        (Some("gated"), Some("absent")),
        (Some("absent"), Some("gated-fast")),
        (None, Some("gated-fast")),
    ] {
        let error = server
            .create_session_with(provider, model)
            .expect_err("an unknown identity cannot be bound");
        assert_eq!(error.status(), 400, "{provider:?}/{model:?}");
    }
}
/// A model that belongs to a different provider is refused at creation
/// rather than resolved through whichever field happened to be read
/// first: a selection that silently contradicts itself is not a
/// selection.
#[test]
fn a_model_from_another_provider_is_refused_at_creation() {
    let mut config = gated_config();
    config
        .add_provider(
            ProviderProfile::new(
                "second",
                "Second",
                AdapterKind::Direct,
                None,
                CredentialRef::env_var("NXA_SERVER_UNIT_ABSENT_7C1E").expect("valid"),
                "m",
            )
            .expect("valid provider builds"),
        )
        .expect("provider admits");
    config
        .add_model(ModelEntry::new("second-fast", "second", "f").expect("valid"))
        .expect("model admits");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("unit executor builds");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(config, None);

    let error = server
        .create_session_with(Some("gated"), Some("second-fast"))
        .expect_err("the pair contradicts itself");
    assert_eq!(error.status(), 400);
    assert_eq!(
        server.pending_sessions.load(Ordering::Acquire),
        0,
        "failed construction releases its admission reservation"
    );
}
/// A submit selection that contradicts the session binding is refused,
/// including any live selection on a demo session. A malformed
/// (non-string) field is refused rather than read as absent.
#[test]
fn a_submit_selection_that_conflicts_with_the_binding_is_refused() {
    for body in [
        submit_body(Some("other"), None),
        submit_body(Some("gated"), Some("other")),
        submit_body(None, Some("other")),
    ] {
        let response = resolve_selection(Some("gated"), Some("gated-fast"), &body)
            .expect_err("a conflicting selection cannot run");
        assert_eq!(response.status, 400, "{body}");
    }
    for body in [
        submit_body(Some("gated"), None),
        submit_body(None, Some("gated-fast")),
    ] {
        let response = resolve_selection(None, None, &body)
            .expect_err("the demo wiring has no live model to record");
        assert_eq!(response.status, 400, "{body}");
    }
    for body in [
        serde_json::json!({ "input": "t", "model": 12 }),
        serde_json::json!({ "input": "t", "provider": ["gated"] }),
    ] {
        let response = resolve_selection(Some("gated"), Some("gated-fast"), &body)
            .expect_err("a non-string selection field is malformed");
        assert_eq!(response.status, 400, "{body}");
    }
}
#[test]
fn idle_reclamation_refunds_only_the_published_session_quota() {
    use nxa_extensions::control::Operation::SessionCreate;
    let (mut server, _runtime) = server_with_gated_config();
    let (control, grant) = extension_test_control();
    server.set_extension_control(control.clone());
    let installation = "a".repeat(64);
    let bind = |id| control.bind_session(&grant, &installation, SessionCreate, id);
    let lease = control
        .lease_session(&grant, &installation, SessionCreate, "idle")
        .unwrap();
    server
        .build_session(
            SessionId::new("idle").unwrap(),
            None,
            None,
            None,
            false,
            false,
            Some(extension::owner(lease)),
            false,
        )
        .unwrap_or_else(|error| panic!("{}", error.message()));
    assert!(bind("replacement").is_err());
    server.cleanup_idle_sessions_at(
        Instant::now() + Duration::from_secs(server.server_settings.session_idle_seconds + 1),
    );
    assert!(server.session("idle").is_none());
    bind("replacement").unwrap();
}
#[test]
fn idle_session_cleanup_waits_for_expiry_and_external_owners() {
    let (server, _runtime) = server_with_gated_config();
    let token = server.create_session().expect("demo session creates");
    let entry = server.session(&token).expect("session is registered");
    let old = Instant::now() - Duration::from_secs(server.server_settings.session_idle_seconds + 1);
    *entry.last_activity.lock().expect("activity lockable") = old;

    server.cleanup_idle_sessions();
    assert!(
        server
            .sessions
            .lock()
            .expect("sessions lockable")
            .contains_key(&token),
        "live Arc owner prevents removal"
    );

    drop(entry);
    server.cleanup_idle_sessions();
    assert!(
        !server
            .sessions
            .lock()
            .expect("sessions lockable")
            .contains_key(&token),
        "expired idle session is reclaimed"
    );
}
#[test]
fn session_admission_rejects_excess_without_evicting_existing_sessions() {
    let (server, _runtime) = server_with_gated_config();
    let mut admitted = Vec::with_capacity(MAX_SESSIONS);
    for _ in 0..MAX_SESSIONS {
        admitted.push(server.create_session().expect("session is under the cap"));
    }
    let error = server
        .create_session_with(None, None)
        .expect_err("session admission is bounded");
    assert_eq!(error.status(), 503);
    assert_eq!(
        server.sessions.lock().expect("sessions lockable").len(),
        MAX_SESSIONS,
        "rejection does not evict an existing session"
    );
}
#[test]
fn idle_cleanup_retains_a_runtime_with_active_work() {
    let (mut server, _runtime) = server_with_gated_config();
    server
        .set_server_settings(&ServerSettings {
            session_idle_seconds: 10,
            ..Default::default()
        })
        .unwrap();
    let token = server.create_session().expect("demo session creates");
    let session = server.session(&token).expect("session is registered");
    let command = SubmitCommand::new(
        session.request_id(),
        session.session.clone(),
        "active cleanup fixture",
        WEB_PROFILE,
    )
    .expect("valid fixture command");
    let runtime = session.runtime.lock().expect("runtime lockable");
    let accepted = server.handle.block_on(runtime.submit(command));
    assert_eq!(accepted.reply(), CommandReply::Accepted);
    let run = accepted.run().expect("accepted run has identity").clone();
    drop(runtime);
    *session.last_run.lock().expect("last run lockable") = Some(run.clone());
    *session.last_activity.lock().expect("activity lockable") =
        Instant::now() - Duration::from_secs(server.server_settings.session_idle_seconds + 1);
    drop(session);

    server.cleanup_idle_sessions();
    assert!(
        server
            .sessions
            .lock()
            .expect("sessions lockable")
            .contains_key(&token),
        "active runtime is never evicted"
    );
    let session = server.session(&token).expect("retained session");

    let cancel = nxa_core::CancelCommand {
        request: session.request_id(),
        run,
    };
    let runtime = session.runtime.lock().expect("runtime lockable");
    let _ = server.handle.block_on(runtime.cancel(cancel));
}
