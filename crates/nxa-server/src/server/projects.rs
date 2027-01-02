use super::*;

impl Server {
    /// Reports the local real-tool mode, the reserved startup workspace, and
    /// operator-added projects. Container clients select by ID only.
    pub(super) fn projects_body(&self) -> Vec<u8> {
        let (mode, enabled, default_root) = match &self.tools_mode {
            #[cfg(unix)]
            ToolsMode::Unrestricted { root } => ("unrestricted", true, Some(root)),
            ToolsMode::Development { root } => ("development", true, Some(root)),
            #[cfg(unix)]
            ToolsMode::RealFiles { root } => ("strict", true, Some(root)),
            #[cfg(not(unix))]
            ToolsMode::RealFiles { root } => {
                let mode = "windows-read-only";
                #[cfg(all(
                    target_os = "windows",
                    target_arch = "x86_64",
                    target_env = "msvc",
                    feature = "windows-beta"
                ))]
                let mode = if self.windows_beta.is_some() {
                    "windows-beta"
                } else {
                    mode
                };
                (mode, true, Some(root))
            }
            ToolsMode::Disabled => ("none", false, None),
            #[cfg(all(unix, feature = "container"))]
            ToolsMode::Container { root, .. } if self.catalog_root().is_some() => {
                ("container", true, Some(root))
            }
            // Only `Container` remains. It exists whenever nxa-bootstrap is
            // built with `container`, which another package in the same build
            // (for example nxa-tui) can enable without nxa-server's feature.
            #[allow(unreachable_patterns)]
            _ => ("container", false, None),
        };
        let mut document = serde_json::json!({
            "enabled": enabled,
            "mode": mode,
            "writable_helpers": mode == "development" && self.auth_token.is_some(),
            "network_access": if matches!(mode, "none" | "windows-read-only") { Value::Null } else { Value::Bool(self.tools_settings.network_access) },
            "projects": [],
        });
        if self.desktop_launcher && mode == "none" {
            document["desktop_project_picker"] = Value::Bool(true);
        }
        #[cfg(unix)]
        if matches!(mode, "development" | "strict" | "container") {
            document["container_supported"] = Value::Bool(cfg!(feature = "container"));
        }
        #[cfg(all(unix, feature = "container"))]
        if mode == "container" {
            if let Ok(limits) = nxa_container::WorkloadLimits::configured() {
                document["limits"] = serde_json::json!({
                    "cpus":limits.cpus, "memory_gib":limits.memory_gib, "pids":limits.pids
                });
            }
            let managed = self
                .container_manager
                .as_ref()
                .map(|(manager, allocation)| (*allocation, manager));
            document["allocation"] = match managed {
                Some((nxa_container::ContainerAllocation::Shared, _)) => {
                    Value::String("shared".into())
                }
                Some((nxa_container::ContainerAllocation::Dedicated, _)) => {
                    Value::String("dedicated".into())
                }
                None => Value::Null,
            };
            let mounts: Vec<Value> = managed.map_or_else(Vec::new, |(_, manager)| {
                manager
                    .mounts()
                    .into_iter()
                    .map(|(name, writable)| serde_json::json!({"name": name, "writable": writable}))
                    .collect()
            });
            document["mounts"] = Value::Array(mounts);
            if let ToolsMode::Container {
                gateway_image,
                workload_image,
                ..
            } = &self.tools_mode
            {
                document["images"] = serde_json::json!({
                    "gateway": gateway_image,
                    "workload": workload_image,
                });
            }
        }
        if mode == "windows-beta" {
            document["automatic_creation"] = Value::Bool(self.desktop_launcher);
            document["automatic_commands"] = Value::Bool(self.desktop_launcher);
        }
        if enabled {
            let mut projects = self.projects.lock().expect("projects lockable");
            if self.reload_projects_locked(&mut projects).is_err() {
                return body_json(serde_json::json!({
                    "enabled": false,
                    "projects": [],
                    "error": "project catalog is unavailable"
                }));
            }
            if let Some(root) = default_root {
                let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
                document["default"] = serde_json::json!({
                    "id": DEFAULT_PROJECT_ID,
                    "name": projects.startup_name(&root).unwrap_or("Startup workspace"),
                });
                if mode != "container" {
                    document["default"]["path"] = serde_json::json!(root.to_string_lossy());
                }
            }
            document["projects"] = Value::Array(
                projects
                    .projects()
                    .iter()
                    .map(|project| {
                        let mut item = serde_json::json!({
                            "id": project.id,
                            "name": project.name,
                            "available": project.available(),
                        });
                        if mode != "container" {
                            item["path"] = serde_json::json!(project.path_text());
                        }
                        item
                    })
                    .collect(),
            );
        }
        body_json(document)
    }
    #[cfg(unix)]
    pub(super) fn pick_project_folder(
        &self,
        picker: impl FnOnce() -> Result<Option<PathBuf>, crate::project_picker::PickerError>,
    ) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        if self.catalog_root().is_none() {
            return error_response(409, "projects are not enabled");
        }
        let Ok(_guard) = self.project_picker.try_lock() else {
            return error_response(409, "a folder dialog is already open on the server");
        };
        match picker() {
            Ok(Some(path)) => match crate::projects::validate_project_root(&path) {
                Ok(path) => json_response(
                    200,
                    body_json(serde_json::json!({
                        "path": path.to_str(),
                        "name": path.file_name().and_then(|name| name.to_str()),
                    })),
                ),
                Err(error) => error_response(400, error.message()),
            },
            Ok(None) => json_response(200, body_json(serde_json::json!({ "cancelled": true }))),
            Err(error) => error_response(503, error.message()),
        }
    }
    /// Adds one validated project root. Requires local real tools and a
    /// writable catalog path for durable admission.
    pub(super) fn add_project(&self, body: &Value) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        if self.catalog_root().is_none() {
            return error_response(409, "projects are not enabled");
        }
        let name = match body.get("name") {
            None => "",
            Some(Value::String(name)) => name,
            Some(_) => return error_response(400, "project name is invalid"),
        };
        let path = match body_str(body, "path") {
            Some(path) => path,
            None => return error_response(400, "project path is invalid"),
        };
        let default_root = self
            .catalog_root()
            .and_then(|root| root.canonicalize().ok());
        if let (Some(default_root), Ok(candidate)) = (default_root, std::fs::canonicalize(path))
            && default_root == candidate
        {
            return error_response(409, "project path is already registered");
        }
        let project = {
            let mut catalog = self.projects.lock().expect("projects lockable");
            match self.update_projects(&mut catalog, |updated| {
                let project = updated.add(name, Path::new(path)).map_err(|error| {
                    let status = match error.kind() {
                        ProjectErrorKind::Invalid => 400,
                        ProjectErrorKind::Conflict => 409,
                        ProjectErrorKind::Io => 500,
                    };
                    error_response(status, error.message())
                })?;
                if let Some(store) = self.session_store.as_ref().filter(|s| s.indexed()) {
                    let scoped = store
                        .project_handle(Some(&project.id))
                        .map_err(|_| error_response(503, "project history unavailable"))?;
                    let history = scoped
                        .list_sessions(1)
                        .map_err(|_| error_response(503, "project history unavailable"))?;
                    if !history.is_empty() {
                        return Err(error_response(
                            409,
                            "project ID already has history; restore the matching project catalog",
                        ));
                    }
                }
                Ok(project)
            }) {
                Ok(project) => project,
                Err(ProjectUpdateError::Rejected(response)) => return response,
                Err(ProjectUpdateError::Persist(error)) => return project_save_error(error),
            }
        };
        let mut reply = serde_json::from_slice::<Value>(&self.projects_body())
            .expect("projects body is valid JSON");
        reply["project"] = serde_json::json!({
            "id": project.id,
            "name": project.name,
        });
        if reply["mode"] != "container" {
            reply["project"]["path"] = serde_json::json!(project.path_text());
        }
        json_response(201, body_json(reply))
    }
    pub(super) fn rename_project(&self, id: &str, body: &Value) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        let Some(root) = self.catalog_root() else {
            return error_response(409, "projects are not enabled");
        };
        let Some(name) =
            body_str(body, "name").filter(|_| body.as_object().is_some_and(|body| body.len() == 1))
        else {
            return error_response(400, "project name is invalid");
        };
        {
            let mut catalog = self.projects.lock().expect("projects lockable");
            let startup_root = if id == DEFAULT_PROJECT_ID {
                root.canonicalize().ok()
            } else {
                None
            };
            let result = self.update_projects(&mut catalog, |updated| {
                if id != DEFAULT_PROJECT_ID && updated.find(id).is_none() {
                    return Err(error_response(404, "project is unknown"));
                }
                updated
                    .rename(id, name, startup_root)
                    .map_err(|error| error_response(400, error.message()))
            });
            match result {
                Ok(()) => {}
                Err(ProjectUpdateError::Rejected(response)) => return response,
                Err(ProjectUpdateError::Persist(error)) => {
                    return project_save_error(error);
                }
            }
        }
        json_response(200, self.projects_body())
    }
    /// Removes one project. The reserved startup workspace cannot be removed
    /// and a project referenced by any retained session is refused so an
    /// already-granted tool root is not silently orphaned.
    pub(super) fn remove_project(&self, id: &str) -> Response {
        self.remove_project_inner(id, false)
    }
    pub(super) fn remove_project_inner(&self, id: &str, delete_sessions: bool) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        if self.catalog_root().is_none() {
            return error_response(409, "projects are not enabled");
        }
        #[cfg(all(unix, feature = "container"))]
        if self.catalog_containers.is_some()
            && self
                .container_manager
                .as_ref()
                .is_some_and(|(manager, _)| manager.mounts().iter().any(|(name, _)| *name == id))
        {
            return error_response(
                409,
                "remove this mount in Execution settings and restart first",
            );
        }
        if id == DEFAULT_PROJECT_ID {
            return error_response(400, "the startup project cannot be removed");
        }
        let mut deleted = Vec::new();
        {
            let mut sessions = self.sessions.lock().expect("sessions lockable");
            let mut bindings = self
                .session_projects
                .lock()
                .expect("session projects lockable");
            let mut catalog = self.projects.lock().expect("projects lockable");
            let result = self.update_projects(&mut catalog, |updated| {
                updated.remove(id).map_err(|e| error_response(404, e.message()))?;
                let mut affected = std::collections::BTreeSet::new();
                for (token, session) in sessions.iter() {
                    if session.project.as_deref() != Some(id) {
                        continue;
                    }
                    if !delete_sessions {
                        return Err(error_response(409, "project is still used by a session"));
                    }
                    if Arc::strong_count(session) != 1 || !self.session_is_reclaimable(session) {
                        return Err(error_response(409, "a project session is busy; try again after it finishes"));
                    }
                    affected.insert(token.clone());
                }
                if let Some(store) = self.session_store.as_ref().filter(|s| s.indexed()) {
                    let Ok(scoped) = store.project_handle(Some(id)) else {
                        return Err(error_response(503, "project history unavailable"));
                    };
                    loop {
                        let Ok(page) = scoped.list_sessions(100) else {
                            return Err(error_response(503, "session store is unavailable"));
                        };
                        if page.is_empty() {
                            break;
                        }
                        if !delete_sessions {
                            return Err(error_response(409, "project still has saved sessions"));
                        }
                        for row in page {
                            let token = row.session.as_str();
                            let owner = sessions.get(token).and_then(|s| {
                                s.runtime
                                    .lock()
                                    .expect("runtime lockable")
                                    .session_store_handle()
                            });
                            if owner
                                .as_ref()
                                .unwrap_or(&scoped)
                                .delete_session(&row.session)
                                .is_err()
                            {
                                return Err(json_response(
                                    409,
                                    body_json(
                                        serde_json::json!({"error":"project removal stopped; session busy or unavailable","deleted_sessions":deleted}),
                                    ),
                                ));
                            }
                            sessions.remove(token);
                            affected.remove(token);
                            deleted.push(token.to_owned());
                        }
                    }
                }
                if delete_sessions {
                    if let Some(bindings) = bindings.as_ref() {
                        affected.extend(
                            bindings
                                .entries
                                .iter()
                                .filter(|(_, project)| project.as_deref() == Some(id))
                                .map(|(token, _)| token.clone()),
                        );
                    }
                    if let Some(store) = &self.session_store
                        && !store.indexed()
                    {
                        let Ok(saved) = store.list_sessions(nxa_core::store::MAX_SESSIONS) else {
                            return Err(error_response(503, "session store is unavailable"));
                        };
                        for session in saved
                            .into_iter()
                            .filter(|entry| affected.contains(entry.session.as_str()))
                        {
                            if store.delete_session(&session.session).is_err() {
                                return Err(json_response(
                                    503,
                                    body_json(serde_json::json!({
                                        "error": "project removal stopped while deleting sessions; some sessions may already have been deleted",
                                        "deleted_sessions": deleted,
                                    })),
                                ));
                            }
                            let token = session.session.as_str();
                            sessions.remove(token);
                            deleted.push(token.to_owned());
                        }
                    }
                    if let Some(bindings) = bindings.as_mut() {
                        let mut entries = bindings.entries.clone();
                        entries.retain(|token, _| !affected.contains(token));
                        if entries.len() != bindings.entries.len()
                            && bindings.save(&entries).is_err()
                        {
                            return Err(json_response(
                                503,
                                body_json(serde_json::json!({
                                    "error": "project removal stopped while saving session bindings",
                                    "deleted_sessions": deleted,
                                })),
                            ));
                        }
                        bindings.entries = entries;
                    }
                    for token in affected {
                        if sessions.remove(&token).is_some() {
                            deleted.push(token);
                        }
                    }
                }
                Ok(())
            });
            match result {
                Ok(()) => {}
                Err(ProjectUpdateError::Rejected(response)) => return response,
                Err(ProjectUpdateError::Persist(error)) => {
                    if delete_sessions {
                        return json_response(
                            500,
                            body_json(serde_json::json!({
                                "error": error.message(),
                                "deleted_sessions": deleted,
                            })),
                        );
                    }
                    return project_save_error(error);
                }
            }
        }
        let body = self.projects_body();
        if !delete_sessions {
            return json_response(200, body);
        }
        let mut inventory: Value =
            serde_json::from_slice(&body).expect("projects body is valid JSON");
        inventory["deleted_sessions"] = serde_json::json!(deleted);
        json_response(200, body_json(inventory))
    }
    /// Installs the project catalog and its optional persistence file.
    /// Startup-only; existing sessions keep their already-bound tool roots.
    pub fn set_projects(&mut self, catalog: ProjectCatalog, path: Option<PathBuf>) {
        self.projects = Mutex::new(catalog);
        self.projects_path = path;
    }
    /// Replaces the in-memory snapshot from the persisted catalog. The caller
    /// must hold the projects mutex so a concurrent server edit cannot be
    /// overtaken by an older read.
    pub(super) fn reload_projects_locked(
        &self,
        catalog: &mut ProjectCatalog,
    ) -> Result<(), ProjectError> {
        let Some(path) = self.projects_path.as_deref() else {
            return Ok(());
        };
        *catalog = ProjectCatalog::load(path)?.unwrap_or_default();
        Ok(())
    }
    /// Applies one catalog mutation to the latest persisted document under
    /// the cross-process catalog lock, then publishes the edited snapshot in
    /// memory. Without a persistence path the edit stays in memory only.
    pub(super) fn update_projects<T>(
        &self,
        catalog: &mut ProjectCatalog,
        edit: impl FnOnce(&mut ProjectCatalog) -> Result<T, Response>,
    ) -> Result<T, ProjectUpdateError> {
        let (value, updated) = if let Some(path) = self.projects_path.as_deref() {
            ProjectCatalog::try_update(
                path,
                |latest| {
                    let value = edit(latest).map_err(ProjectUpdateError::Rejected)?;
                    Ok((value, latest.clone()))
                },
                ProjectUpdateError::Persist,
            )?
        } else {
            let mut updated = catalog.clone();
            let value = edit(&mut updated).map_err(ProjectUpdateError::Rejected)?;
            (value, updated)
        };
        *catalog = updated;
        Ok(value)
    }
    pub(super) fn session_project<'a>(&self, requested: Option<&'a str>) -> Option<&'a str> {
        requested.or(self.startup_project_history.then_some(DEFAULT_PROJECT_ID))
    }
    /// Loads the Web project bindings beside the locked session store.
    pub fn load_session_projects(&mut self, directory: &Path) -> std::io::Result<()> {
        if self
            .session_store
            .as_ref()
            .is_some_and(SessionStoreHandle::indexed)
        {
            return Ok(());
        }
        let path = directory.join("session-projects.json");
        let entries = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(error) => return Err(error),
        };
        *self
            .session_projects
            .get_mut()
            .expect("session projects lockable") = Some(SessionProjects { path, entries });
        Ok(())
    }
}
