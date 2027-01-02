use super::*;

impl Server {
    /// Returns the redacted configuration summary: identities, labels,
    /// credential variable names, favourites, and recents. The document
    /// holds no secret values, so nothing here can disclose one.
    pub(super) fn config_summary(&self) -> Response {
        let config = self.config.lock().expect("config lockable");
        let mut document = summary(&config);
        document["version"] = Value::String(env!("CARGO_PKG_VERSION").to_owned());
        json_response(200, body_json(document))
    }
    /// Updates generation behavior only; display and historical replay are independent.
    pub(super) fn update_thinking(&self, body: &Value) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        if body.as_object().is_none_or(|fields| fields.len() != 1)
            || body.get("task_reasoning_effort").is_none()
        {
            return error_response(400, "task reasoning effort is required");
        }
        let effort = match optional_task_reasoning_effort(body) {
            Ok(Some(effort)) => effort,
            _ => return error_response(400, "task reasoning effort is invalid"),
        };
        let mut config = self.config.lock().expect("config lockable");
        let result = self.apply_config_edit(&mut config, &|next| -> Result<(), ConfigError> {
            next.set_task_reasoning_effort(effort);
            Ok(())
        });
        if result.is_err() {
            return error_response(500, "configuration could not be saved");
        }
        json_response(200, body_json(summary(&config)))
    }
    // Freeze the report with the backend, even if the embedding host later
    // changes its default for new sessions.
    pub(super) fn execution_report(&self) -> Value {
        if let Some(backend_id) = &self.host_backend {
            return serde_json::json!({
                "backend": "external",
                "permission_mode": Value::Null,
                "backend_id": backend_id,
            });
        }
        let (backend, mode) = match &self.tools_mode {
            ToolsMode::Disabled => ("none", None),
            ToolsMode::RealFiles { .. } => ("local", Some("strict")),
            ToolsMode::Development { .. } => ("local", Some("development")),
            #[cfg(unix)]
            ToolsMode::Unrestricted { .. } => ("local", Some("unrestricted")),
            #[allow(unreachable_patterns)]
            _ => ("container", None),
        };
        serde_json::json!({"backend":backend, "permission_mode":mode})
    }
    // Share the locked read/modify/write path across edits with the same result type.
    pub(super) fn apply_config_edit<T, E>(
        &self,
        config: &mut UserConfig,
        edit: &dyn Fn(&mut UserConfig) -> Result<T, E>,
    ) -> Result<T, UpdateError<E>> {
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        if let Some(store) = &self.windows_config {
            let mut next = config.clone();
            let value = edit(&mut next).map_err(UpdateError::Edit)?;
            store
                .update(config, &next, None)
                .map_err(UpdateError::Save)?;
            *config = next;
            return Ok(value);
        }
        match self.config_path.as_deref() {
            None => {
                let mut next = config.clone();
                let value = edit(&mut next).map_err(UpdateError::Edit)?;
                *config = next;
                Ok(value)
            }
            Some(path) => nxa_config::store::update(path, config, edit),
        }
    }
    /// Stored credentials live beside the configured document. Without a
    /// configured path, the platform default is used, matching selection.
    pub(super) fn credentials_path(&self) -> Option<PathBuf> {
        nxa_bootstrap::session::credentials_path(self.config_path.as_deref())
    }
    #[cfg(unix)]
    pub(super) fn local_skills(&self, preview: Option<&Value>) -> Response {
        use nxa_tools::skills::{SkillCatalog, SkillId};

        if self.auth_token.is_none() {
            return error_response(403, "skills require an authenticated server");
        }
        // Project Skills require a separate trust decision. Browsing a
        // project or selecting it for tools does not make it a Skill source.
        let catalog = SkillCatalog::for_user_config(self.config_path.as_deref());
        if let Some(body) = preview {
            let Some(id) = body
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| SkillId::parse(id).ok())
            else {
                return error_response(400, "invalid skill ID");
            };
            return match catalog.load(&id) {
                Ok(text) => json_response(200, body_json(serde_json::json!({"text":text}))),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    error_response(404, "skill not available")
                }
                Err(_) => error_response(422, "skill could not be read"),
            };
        }
        match catalog.discover() {
            Ok(entries) => {
                let items: Vec<_> = entries.into_iter().map(|(id, entry)| {
                    serde_json::json!({"id":id.to_string(),"name":entry.name,"description":entry.description})
                }).collect();
                json_response(200, body_json(serde_json::json!({"items": items})))
            }
            Err(_) => error_response(500, "skill directory could not be read"),
        }
    }
}

impl Server {
    /// the document. A run submitted without a model has no entry and is
    /// skipped without touching the configuration.
    ///
    /// The map entry is consumed on the first successful attribution, so a
    /// watcher/SSE race cannot double-count and an abandoned stream does not
    /// retain usage forever. Recording is applied to the in-memory
    /// document first, so a failed save leaves usage visible in `GET
    /// /config` and is reported on stderr rather than discarded; the run
    /// itself has already finished and its outcome is never retracted.
    pub(super) fn record_model_use(&self, run: &str) {
        // Keep attribution and persistence serialized with other consumers of
        // this association. An SSE consumer must not observe an absent entry
        // and publish its terminal frame while a watcher is still saving it.
        let mut run_models = self.run_models.lock().expect("run model map lockable");
        let Some(model) = run_models.remove(run) else {
            return;
        };
        if nxa_config::presets::free_model(&model).is_some() {
            return;
        }
        let mut config = self.config.lock().expect("config lockable");
        match self.apply_config_edit(&mut config, &|next| next.record_use(&model)) {
            Ok(()) => {}
            Err(UpdateError::Edit(error)) => {
                eprintln!("nxa-server: model usage was not recorded ({error})");
            }
            Err(UpdateError::Lock(error) | UpdateError::Load(error) | UpdateError::Save(error)) => {
                eprintln!("nxa-server: configuration could not be saved ({error})");
            }
        }
    }
}
