use super::*;

#[test]
fn default_tools_are_disabled_and_serialized_as_none() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let server = Server::new(executor.handle().clone());
    assert_eq!(server.tools_mode, ToolsMode::Disabled);
    let body: Value = serde_json::from_slice(&server.projects_body()).unwrap();
    assert_eq!(body["mode"], "none");
    assert_eq!(body["enabled"], false);
    assert!(body["network_access"].is_null());
    assert!(body.get("default").is_none());
    assert!(body["projects"].as_array().unwrap().is_empty());
    let assembly = server
        .session_assembly(None)
        .ok()
        .expect("disabled tools assemble cleanly");
    assert!(assembly.tools.is_empty());
    assert!(assembly.workspace.is_none());
    assert_eq!(
        server
            .create_session_in_project(None, None, "default")
            .unwrap_err()
            .status(),
        400
    );
}
#[test]
fn scripted_test_fixtures_keep_test_tools_without_enabling_projects() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let server = Server::scripted_for_tests(executor.handle().clone());
    assert_eq!(server.tools_mode, ToolsMode::Disabled);
    let assembly = server
        .session_assembly(None)
        .ok()
        .expect("scripted test tools assemble cleanly");
    assert!(!assembly.tools.is_empty());
    assert!(assembly.workspace.is_none());
    assert_eq!(
        server
            .create_session_in_project(None, None, "default")
            .unwrap_err()
            .status(),
        400
    );
}
#[test]
fn tools_settings_are_atomic_and_rejected_with_sessions_or_reservations() {
    let (mut server, _runtime) = server_with_gated_config();
    assert_eq!(server.tools_settings, ToolsSettings::default());
    let settings = ToolsSettings {
        network_access: false,
        permission_mode: None,
        list_entry_limit: 1,
        search_file_bytes: 4,
    };
    server.set_tools_settings(&settings).unwrap();
    for invalid in [
        ToolsSettings {
            list_entry_limit: 0,
            ..settings.clone()
        },
        ToolsSettings {
            list_entry_limit: nxa_core::LIST_ENTRY_LIMIT + 1,
            ..settings.clone()
        },
        ToolsSettings {
            search_file_bytes: 0,
            ..settings.clone()
        },
        ToolsSettings {
            search_file_bytes: nxa_core::SEARCH_FILE_BYTES + 1,
            ..settings.clone()
        },
    ] {
        assert!(server.set_tools_settings(&invalid).is_err());
        assert_eq!(server.tools_settings, settings);
    }
    server.pending_sessions.store(1, Ordering::Release);
    assert!(
        server
            .set_tools_settings(&ToolsSettings::default())
            .is_err()
    );
    assert_eq!(server.tools_settings, settings);
    server.pending_sessions.store(0, Ordering::Release);
    server.create_session().unwrap();
    assert!(
        server
            .set_tools_settings(&ToolsSettings::default())
            .is_err()
    );
    assert_eq!(server.tools_settings, settings);
}
#[test]
fn server_settings_are_atomic_and_rejected_with_sessions_or_reservations() {
    let (mut server, _runtime) = server_with_gated_config();
    assert_eq!(server.server_settings, ServerSettings::default());
    let settings = ServerSettings {
        max_connections: 2,
        max_sessions: 2,
        session_idle_seconds: 10,
        session_cleanup_interval_seconds: 3,
        exploration_models: Vec::new(),
    };
    server.set_server_settings(&settings).unwrap();
    for invalid in [
        ServerSettings {
            max_connections: 65,
            ..settings.clone()
        },
        ServerSettings {
            max_sessions: 129,
            ..settings.clone()
        },
        ServerSettings {
            session_idle_seconds: 0,
            ..settings.clone()
        },
        ServerSettings {
            session_cleanup_interval_seconds: 86_401,
            ..settings.clone()
        },
    ] {
        assert!(server.set_server_settings(&invalid).is_err());
        assert_eq!(server.server_settings, settings);
    }
    server.pending_sessions.store(1, Ordering::Release);
    assert!(
        server
            .set_server_settings(&ServerSettings::default())
            .is_err()
    );
    assert_eq!(server.server_settings, settings);
    server.pending_sessions.store(0, Ordering::Release);
    server.create_session().unwrap();
    assert!(
        server
            .set_server_settings(&ServerSettings::default())
            .is_err()
    );
    assert_eq!(server.server_settings, settings);
}
#[test]
fn provider_settings_are_installed_atomically_and_defaults_are_preserved() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    assert_eq!(server.provider_settings, ProviderSettings::default());
    let settings = ProviderSettings {
        connect_timeout_seconds: 4,
        context_discovery_timeout_seconds: 3,
        fallback_call_timeout_seconds: 90,
        retry_backoff_seconds: vec![2, 4],
    };
    server.set_provider_settings(&settings).unwrap();
    assert_eq!(server.provider_settings, settings);
    let invalid = ProviderSettings {
        retry_backoff_seconds: Vec::new(),
        ..settings.clone()
    };
    assert!(server.set_provider_settings(&invalid).is_err());
    assert_eq!(server.provider_settings, settings);
}
/// Context configuration is local metadata for every supported protocol.
#[test]
fn selected_context_settings_reach_all_protocol_adapters_without_network_io() {
    use nxa_core::{ContextWindowSource, ProviderPort};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    for protocol in ["chat_completions", "openai_responses", "anthropic_messages"] {
        let config = UserConfig::from_json(
            &serde_json::json!({
                "revision": 2,
                "context_management": {"trigger_percent": 70},
                "providers": [{
                    "id": "configured", "display_name": "Configured", "adapter": "direct",
                    "protocol": protocol, "endpoint": "http://127.0.0.1:1/v1",
                    "credential": {"env": "PATH"}, "default_model": "default",
                    "context_window_tokens": 94_208
                }],
                "models": [{
                    "id": "other", "provider": "configured", "name": "other",
                    "context_window_tokens": 32_768,
                    "context_management": {"trigger_percent": 60, "target_percent": 5}
                }], "favourites": [], "recent": []
            })
            .to_string(),
        )
        .unwrap();
        let mut server = Server::scripted_for_tests(runtime.handle().clone());
        server.set_config(config, None);
        let defaults = server
            .select_provider("configured", None)
            .unwrap_or_else(|_| panic!("configured default adapter must resolve"))
            .0
            .context_management();
        assert_eq!(defaults.policy.trigger_percent(), 70);
        assert_eq!(defaults.window.unwrap().tokens(), 94_208);
        let selected = server
            .select_provider("configured", Some("other"))
            .unwrap_or_else(|_| panic!("configured selected adapter must resolve"))
            .0
            .context_management();
        assert_eq!(selected.policy.trigger_percent(), 60);
        assert_eq!(selected.policy.target_percent(), 5);
        assert_eq!(selected.window.unwrap().tokens(), 32_768);
        assert_eq!(
            selected.window.unwrap().source(),
            ContextWindowSource::Configured
        );
    }
}
/// The favourites handlers answer with the resulting list, so a client
/// never has to re-read the document to learn what changed. `save`
/// failing is reported as such while the in-memory change stands.
#[test]
fn favourites_handlers_report_the_resulting_list() {
    let (server, _runtime) = server_with_gated_config();
    let response = server.add_favourite(&serde_json::json!({ "id": "gated-fast" }));
    assert_eq!(response.status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&response.body).expect("JSON body")["favourites"],
        serde_json::json!(["gated-fast"])
    );

    let response = server.add_favourite(&serde_json::json!({ "id": "absent" }));
    assert_eq!(response.status, 400, "an unknown model is invalid input");

    let response = server.remove_favourite("gated-fast");
    assert_eq!(response.status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&response.body).expect("JSON body")["favourites"],
        serde_json::json!([])
    );
    let response = server.remove_favourite("gated-fast");
    assert_eq!(response.status, 404, "removing twice is a missing target");
}
/// A removal that exists succeeds and is durable; one that does not is
/// a missing target, distinct from the unknown-model refusal of the
/// addition path even though both are "unknown" in different senses.
///
/// Exercised here rather than over a socket to keep file persistence
/// assertions hermetic.
#[test]
fn removing_a_favourite_answers_with_the_resulting_list() {
    let directory =
        std::env::temp_dir().join(format!("nxa-server-unit-fav-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("temp directory is creatable");
    let path = directory.join("config.json");

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("unit executor builds");
    let mut config = gated_config();
    config
        .add_favourite("gated-fast")
        .expect("favourite admits");
    nxa_config::save(&config, &path).expect("document saves");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(config, Some(path.clone()));

    assert_eq!(server.remove_favourite("gated-fast").status, 200);
    assert!(
        nxa_config::load(&path)
            .expect("document loads")
            .expect("document exists")
            .favourites()
            .is_empty(),
        "the removal reached the configured file"
    );

    // A model that exists but is not a favourite, an id that was never
    // configured, and a repeated removal are all missing targets, and
    // none of them disturbs the stored list.
    assert_eq!(server.remove_favourite("gated-fast").status, 404);
    assert_eq!(server.remove_favourite("absent").status, 404);
    assert_eq!(server.remove_favourite("").status, 404);
    assert!(
        nxa_config::load(&path)
            .expect("document loads")
            .expect("document exists")
            .favourites()
            .is_empty(),
        "a refused removal leaves the document untouched"
    );
    let _ = std::fs::remove_dir_all(&directory);
}
