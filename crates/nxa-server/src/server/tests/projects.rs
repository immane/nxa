use super::*;

#[test]
fn project_picker_validates_results_and_serializes_dialogs_without_registering_projects() {
    use crate::project_picker::PickerError;
    let (mut server, _runtime) = server_with_gated_config();
    assert_eq!(
        server
            .pick_project_folder(|| panic!("no authentication"))
            .status,
        503
    );
    server.set_auth_token(&"a".repeat(64)).unwrap();
    assert_eq!(
        server
            .pick_project_folder(|| panic!("no real tools"))
            .status,
        409
    );
    let root = std::env::temp_dir().join(format!(
        "nxa-picker-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    server
        .set_tools_mode(ToolsMode::Development { root: root.clone() })
        .unwrap();
    let selected = server.pick_project_folder(|| Ok(Some(root.clone())));
    assert_eq!(selected.status, 200);
    let selected: Value = serde_json::from_slice(&selected.body).unwrap();
    assert_eq!(
        selected["path"],
        std::fs::canonicalize(&root).unwrap().to_str().unwrap()
    );
    assert_eq!(
        selected["name"],
        root.file_name().unwrap().to_str().unwrap()
    );
    assert!(server.projects.lock().unwrap().projects().is_empty());
    assert_eq!(
        server
            .pick_project_folder(|| Ok(Some(PathBuf::from("/"))))
            .status,
        400
    );
    assert_eq!(
        server
            .pick_project_folder(|| Ok(Some(PathBuf::from("relative"))))
            .status,
        400
    );
    assert_eq!(
        server
            .pick_project_folder(|| Err(PickerError::TimedOut))
            .status,
        503
    );
    let cancelled = server.pick_project_folder(|| {
        assert_eq!(
            server
                .pick_project_folder(|| panic!("second dialog"))
                .status,
            409
        );
        Ok(None)
    });
    assert_eq!(cancelled.status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&cancelled.body).unwrap()["cancelled"],
        true
    );
    assert_eq!(
        server.pick_project_folder(|| Ok(None)).status,
        200,
        "dialog lock released"
    );
    std::fs::remove_dir(root).unwrap();
}
#[cfg(all(unix, feature = "container"))]
#[test]
fn shared_mounts_require_catalog_ids_and_keep_project_selection() {
    let (mut server, _runtime) = server_with_gated_config();
    server.set_auth_token(&"a".repeat(64)).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let peer = root.parent().unwrap().join("nxa-container");
    let mut catalog = ProjectCatalog::default();
    let id = catalog.add("Peer", &peer).unwrap().id.clone();
    server.set_projects(catalog, None);
    server.set_container_allocation(nxa_container::ContainerAllocation::Shared);
    for invalid in [
        "",
        "unknown:ro",
        "/tmp:rw",
        "project-1:invalid",
        "project-1:ro,project-1:rw",
    ] {
        assert!(server.set_catalog_mounts(&root, invalid).is_err());
    }
    server
        .set_catalog_mounts(&root, &format!("{id}:ro"))
        .unwrap();
    server
        .set_tools_mode(ToolsMode::Container {
            root,
            gateway_image: "gateway".into(),
            workload_image: "workload".into(),
        })
        .unwrap();
    let projects: Value = serde_json::from_slice(&server.projects_body()).unwrap();
    assert_eq!(projects["enabled"], true);
    assert_eq!(
        projects["mounts"],
        serde_json::json!([{"name":id,"writable":false}])
    );
    assert!(projects["projects"][0].get("path").is_none());
    assert_eq!(server.remove_project(&id).status, 409);
}
#[cfg(all(unix, feature = "container"))]
#[test]
#[ignore = "requires disposable Docker workspace and pinned local images"]
fn docker_project_session_round_trip() {
    let root = PathBuf::from(std::env::var_os("NXA_TEST_CONTAINER_WORKSPACE").unwrap());
    let base = root.join(format!("resume-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let project = base.join("project");
    let startup = base.join("startup");
    std::fs::create_dir(&project).unwrap();
    std::fs::create_dir(&startup).unwrap();
    let directory = base.join("history");
    let mut catalog = ProjectCatalog::default();
    let id = catalog.add("Example", &project).unwrap().id.clone();
    let mut token = String::new();
    for (step, prompt) in ["local first", "container second", "local again"]
        .iter()
        .enumerate()
    {
        let (mut server, runtime) = server_with_gated_config();
        server.set_auth_token(&"a".repeat(64)).unwrap();
        server.set_session_store(SessionStoreHandle::new(Box::new(
            nxa_session::DirectorySessionStore::open_unified(&directory).unwrap(),
        )));
        server.set_projects(catalog.clone(), None);
        let mode = if step == 1 {
            server.set_container_allocation(nxa_container::ContainerAllocation::Dedicated);
            ToolsMode::Container {
                root: startup.clone(),
                gateway_image: std::env::var("NXA_TEST_GATEWAY_IMAGE").unwrap(),
                workload_image: std::env::var("NXA_TEST_WORKLOAD_IMAGE").unwrap(),
            }
        } else {
            ToolsMode::Development {
                root: startup.clone(),
            }
        };
        server.set_tools_mode(mode).unwrap();
        if step == 0 {
            token = server
                .create_session_in_project(None, None, &id)
                .unwrap_or_else(|e| panic!("{}", e.message()));
        } else {
            let listed: Value = serde_json::from_slice(&server.saved_sessions().body).unwrap();
            assert_eq!(listed["sessions"][0]["project"], id);
            let restored = server
                .restore_session(&token, None, None, Some(&id), true)
                .unwrap_or_else(|e| panic!("{}", e.message()));
            assert_eq!(restored, token);
            let history: Value =
                serde_json::from_slice(&server.saved_history(&token, 0, 100).body).unwrap();
            assert_eq!(history["items"][0]["text"], "local first");
            if step == 2 {
                assert!(history.to_string().contains("container second"));
            }
        }
        let server = Arc::new(server);
        let entry = server.sessions.lock().unwrap()[&token].clone();
        assert_eq!(
            server
                .submit_run(&entry, &serde_json::json!({"input":prompt}))
                .unwrap()
                .status,
            201
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !server.session_is_reclaimable(&entry) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(entry);
        drop(server);
        drop(runtime);
    }
    std::fs::remove_dir_all(base).unwrap();
}
#[test]
fn project_rename_preserves_ids_paths_and_the_catalog_format() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let root = std::env::temp_dir().join(format!("nxa-rename-projects-{}", std::process::id()));
    let startup = root.join("startup");
    let folder = root.join("registered");
    std::fs::create_dir_all(&startup).unwrap();
    std::fs::create_dir(&folder).unwrap();
    let catalog_path = root.join("projects.json");
    let mut catalog = ProjectCatalog::default();
    let project = catalog.add("Original", &folder).unwrap();
    catalog.save(&catalog_path).unwrap();
    let mut server = Server::scripted_for_tests(executor.handle().clone());
    server
        .set_tools_mode(ToolsMode::Development {
            root: startup.clone(),
        })
        .unwrap();
    server.set_projects(catalog, Some(catalog_path.clone()));
    assert_eq!(
        server
            .rename_project(&project.id, &serde_json::json!({"name":"New"}))
            .status,
        503
    );
    server.set_auth_token(&"a".repeat(64)).unwrap();

    for body in [
        serde_json::json!({"name":"  "}),
        serde_json::json!({"name":"New","path":"/other"}),
    ] {
        assert_eq!(server.rename_project(&project.id, &body).status, 400);
    }
    assert_eq!(
        server
            .rename_project("project-999", &serde_json::json!({"name":"New"}))
            .status,
        404
    );
    assert_eq!(
        server
            .rename_project(&project.id, &serde_json::json!({"name":" Renamed "}))
            .status,
        200
    );
    let saved = std::fs::read_to_string(&catalog_path).unwrap();
    let reply = server.rename_project(DEFAULT_PROJECT_ID, &serde_json::json!({"name":"Primary"}));
    assert_eq!(reply.status, 200);
    let inventory: Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(inventory["default"]["name"], "Primary");
    assert_eq!(inventory["projects"][0]["id"], project.id);
    assert_eq!(inventory["projects"][0]["name"], "Renamed");
    assert_eq!(inventory["projects"][0]["path"], project.path_text());
    assert_eq!(std::fs::read_to_string(&catalog_path).unwrap(), saved);
    let restored = ProjectCatalog::load(&catalog_path).unwrap().unwrap();
    assert_eq!(
        restored.startup_name(&startup.canonicalize().unwrap()),
        Some("Primary")
    );
    assert_eq!(restored.startup_name(&folder.canonicalize().unwrap()), None);
    assert_eq!(server.remove_project(DEFAULT_PROJECT_ID).status, 400);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn shared_indexed_history_survives_catalog_edits_and_unavailable_project() {
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore,
    };
    use nxa_session::DirectorySessionStore;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "nxa-shared-project-history-{}-{nonce}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let startup = base.join("startup");
    let project = base.join("project");
    let extra = base.join("extra");
    std::fs::create_dir_all(&startup).unwrap();
    std::fs::create_dir(&project).unwrap();
    std::fs::create_dir(&extra).unwrap();
    let catalog_path = base.join("projects.json");
    let mut catalog = ProjectCatalog::default();
    let project_entry = catalog.add("Project", &project).unwrap();
    catalog.save(&catalog_path).unwrap();

    let store_root = base.join("sessions");
    let store = DirectorySessionStore::open_unified(&store_root).unwrap();
    let mut writer = store.for_project(&project_entry.id).unwrap();
    let session = SessionId::new("sess-shared-project-history").unwrap();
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
            &RunId::new("run-shared-history").unwrap(),
            &[ModelContextItem::user_text("shared project task").unwrap()],
        )
        .unwrap();
    drop(writer);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_auth_token(&"a".repeat(64)).unwrap();
    server
        .set_tools_mode(ToolsMode::Development {
            root: startup.clone(),
        })
        .unwrap();
    server.load_session_projects(&base).unwrap();
    server.set_session_store(SessionStoreHandle::new(Box::new(store)));
    server.load_session_projects(&base).unwrap();
    assert!(server.session_projects.get_mut().unwrap().is_none());
    server.set_projects(catalog, Some(catalog_path.clone()));

    // An external TUI/App onboarding write adds another project to the
    // shared catalog while this Server still holds the startup snapshot.
    let mut external = ProjectCatalog::load(&catalog_path).unwrap().unwrap();
    let extra_entry = external.add("Extra", &extra).unwrap();
    external.save(&catalog_path).unwrap();

    let inventory: Value = serde_json::from_slice(&server.projects_body()).unwrap();
    let projects = inventory["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 2, "external addition is visible live");
    assert_eq!(projects[0]["id"], project_entry.id);
    assert_eq!(projects[1]["id"], extra_entry.id);

    let listed: Value = serde_json::from_slice(&server.saved_sessions().body).unwrap();
    let rows = listed["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["session"], session.as_str());
    assert_eq!(rows[0]["project"], project_entry.id);
    let history: Value =
        serde_json::from_slice(&server.saved_history(session.as_str(), 0, 100).body).unwrap();
    assert_eq!(history["items"][0]["text"], "shared project task");

    // The stale Server edit merges with the external addition and does
    // not disturb the existing project binding or history.
    assert_eq!(
        server
            .rename_project(
                &extra_entry.id,
                &serde_json::json!({"name":"Extra renamed"})
            )
            .status,
        200
    );
    let saved = ProjectCatalog::load(&catalog_path).unwrap().unwrap();
    assert_eq!(saved.find(&project_entry.id).unwrap().name, "Project");
    assert_eq!(saved.find(&extra_entry.id).unwrap().name, "Extra renamed");
    let restored = server
        .restore_session(session.as_str(), None, None, Some(&project_entry.id), true)
        .unwrap_or_else(|error| {
            panic!(
                "shared session restores: HTTP {} {}",
                error.status(),
                error.message()
            )
        });
    assert_eq!(restored, session.as_str());
    drop(server);
    drop(runtime);

    // A missing root keeps its stable ID and saved history, but a new
    // session cannot use it until the root validates again.
    std::fs::remove_dir_all(&project).unwrap();
    let reopened = DirectorySessionStore::open_unified(&store_root).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_auth_token(&"a".repeat(64)).unwrap();
    server
        .set_tools_mode(ToolsMode::Development { root: startup })
        .unwrap();
    server.set_session_store(SessionStoreHandle::new(Box::new(reopened)));
    server.set_projects(
        ProjectCatalog::load(&catalog_path).unwrap().unwrap(),
        Some(catalog_path.clone()),
    );

    let listed: Value = serde_json::from_slice(&server.saved_sessions().body).unwrap();
    let rows = listed["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["session"], session.as_str());
    assert_eq!(rows[0]["project"], project_entry.id);
    let history: Value =
        serde_json::from_slice(&server.saved_history(session.as_str(), 0, 100).body).unwrap();
    assert_eq!(history["items"][0]["text"], "shared project task");
    let refused = server
        .restore_session(session.as_str(), None, None, Some(&project_entry.id), true)
        .unwrap_err();
    assert_eq!(refused.status(), 400);
    assert!(refused.message().contains("unavailable"));
    let inventory: Value = serde_json::from_slice(&server.projects_body()).unwrap();
    assert_eq!(inventory["projects"][0]["id"], project_entry.id);
    assert_eq!(inventory["projects"][0]["available"], false);
    assert_eq!(inventory["projects"][1]["id"], extra_entry.id);
    drop(server);
    drop(runtime);
    std::fs::remove_dir_all(base).unwrap();
}
