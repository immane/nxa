use super::*;

pub(super) fn write_logged_response(
    stream: &mut TcpStream,
    request: Option<&Request>,
    response: &Response,
    started: Instant,
) {
    let sent = http::write_response(stream, response).is_ok();
    let status = response.status;
    if status < 400 && sent && request.is_some_and(|request| request.method == "GET") {
        return;
    }
    let (method, endpoint) = request.map_or(("unknown", "invalid_request"), |request| {
        (
            request.method.as_str(),
            diagnostic_endpoint(&request.method, request.route_path()),
        )
    });
    logging::event(
        "http.response",
        format_args!(
            "method={method} endpoint={endpoint} status={status} sent={sent} elapsed_ms={}",
            started.elapsed().as_millis(),
        ),
    );
}
pub(super) fn diagnostic_endpoint(method: &str, path: &str) -> &'static str {
    if path.starts_with("/extensions/v1/") {
        return "extension";
    }
    match route_path(method, path) {
        Route::RestoreSaved { .. } => "session.restore",
        Route::CreateSession => "session.create",
        Route::DeleteSaved { .. } => "session.delete",
        Route::SavedHistory { .. } => "session.history",
        Route::Snapshot { .. } => "run.snapshot",
        Route::SubmitRun { .. } => "run.submit",
        Route::Cancel { .. } => "run.cancel",
        Route::Decide { .. } => "run.approval",
        Route::Events { .. } => "run.events",
        Route::ListInbox { .. } | Route::RemoveInbox { .. } | Route::StartInbox { .. } => "inbox",
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        Route::TaskList { .. } | Route::TaskOutput { .. } | Route::StopTask { .. } => {
            "session.tasks"
        }
        _ => "other",
    }
}
/// Matches a method plus route path to a [`Route`]. Any `?query` suffix
/// is stripped before matching; handlers read it separately.
pub(super) fn route_path<'a>(method: &str, path: &'a str) -> Route<'a> {
    let path = path.split('?').next().unwrap_or(path);
    let segments: Vec<&str> = path.split('/').collect();
    match (method, segments.as_slice()) {
        ("GET", ["", "health"]) => Route::Health,
        ("POST", ["", "desktop-login"]) => Route::DesktopLogin,
        ("POST", ["", "desktop-login", "issue"]) => Route::IssueDesktopLogin,
        ("GET", ["", "sessions"]) => Route::ListSessions,
        ("POST", ["", "sessions", "desktop-selection"]) => Route::SelectDesktopSession,
        ("POST", ["", "sessions"]) => Route::CreateSession,
        ("POST", ["", "sessions", session, "restore"]) => Route::RestoreSaved { session },
        ("POST", ["", "sessions", "project-import"]) => Route::ImportSessionProjects,
        ("GET", ["", "sessions", session, "history"]) => Route::SavedHistory { session },
        ("POST", ["", "sessions", session, "project-image"]) if !session.is_empty() => {
            Route::ProjectImage { session }
        }
        ("DELETE", ["", "sessions", session]) if !session.is_empty() => {
            Route::DeleteSaved { session }
        }
        ("POST", ["", "sessions", session, "runs"]) => Route::SubmitRun { session },
        ("POST", ["", "sessions", session, "attachments"]) if !session.is_empty() => {
            Route::StageAttachments { session }
        }
        ("POST", ["", "sessions", session, "side-question"]) if !session.is_empty() => {
            Route::SideQuestion { session }
        }
        ("GET", ["", "sessions", session, "inbox"]) if !session.is_empty() => {
            Route::ListInbox { session }
        }
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        ("GET", ["", "sessions", session, "tasks"]) if !session.is_empty() => {
            Route::TaskList { session }
        }
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        ("GET", ["", "sessions", session, "tasks", task, "output"])
            if !session.is_empty() && !task.is_empty() =>
        {
            Route::TaskOutput { session, task }
        }
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        ("POST", ["", "sessions", session, "tasks", task, "stop"])
            if !session.is_empty() && !task.is_empty() =>
        {
            Route::StopTask { session, task }
        }
        ("DELETE", ["", "sessions", session, "inbox", id])
            if !session.is_empty() && !id.is_empty() =>
        {
            Route::RemoveInbox { session, id }
        }
        ("POST", ["", "sessions", session, "inbox", id, "start"])
            if !session.is_empty() && !id.is_empty() =>
        {
            Route::StartInbox { session, id }
        }
        ("GET", ["", "sessions", session, "snapshot"]) => Route::Snapshot { session },
        ("POST", ["", "sessions", session, "runs", run, "cancel"]) => {
            Route::Cancel { session, run }
        }
        ("POST", ["", "sessions", session, "runs", run, "approve"]) => Route::Decide {
            session,
            run,
            decision: Decision::Approve,
        },
        ("POST", ["", "sessions", session, "runs", run, "deny"]) => Route::Decide {
            session,
            run,
            decision: Decision::Deny,
        },
        ("GET", ["", "sessions", session, "runs", run, "events"]) => Route::Events { session, run },
        ("GET", ["", "sessions", session, "runs", run, "helpers", job]) => {
            Route::HelperPreview { session, run, job }
        }
        ("GET", ["", "config"]) => Route::Config,
        ("POST", ["", "config", "thinking"]) => Route::UpdateThinking,
        ("POST", ["", "config", "favourites"]) => Route::AddFavourite,
        // An empty trailing segment is a malformed path, not a request to
        // remove the empty id: `/config/favourites/` must not reach the
        // handler as a well-formed removal.
        ("DELETE", ["", "config", "favourites", model]) if !model.is_empty() => {
            Route::RemoveFavourite { model }
        }
        ("POST", ["", "config", "providers"]) => Route::UpsertProvider,
        ("POST", ["", "config", "model-catalog"]) => Route::ModelCatalog,
        ("DELETE", ["", "config", "providers", provider]) if !provider.is_empty() => {
            Route::RemoveProvider { provider }
        }
        ("POST", ["", "config", "models"]) => Route::UpsertModel,
        ("POST", ["", "config", "models", model]) if !model.is_empty() => {
            Route::EditModel { model }
        }
        ("DELETE", ["", "config", "models", model]) if !model.is_empty() => {
            Route::RemoveModel { model }
        }
        ("GET", ["", "projects"]) => Route::Projects,
        ("GET", ["", "skills"]) => Route::Skills,
        ("POST", ["", "skills", "preview"]) => Route::PreviewSkill,
        ("GET", ["", "plugins"]) => Route::Plugins,
        ("POST", ["", "plugins"]) => Route::EditPlugins,
        ("POST", ["", "projects", project, "files"]) if !project.is_empty() => {
            Route::BrowseProject { project }
        }
        ("POST", ["", "projects"]) => Route::AddProject,
        ("POST", ["", "projects", "pick-folder"]) => Route::PickProjectFolder,
        ("POST", ["", "projects", project, "rename"]) if !project.is_empty() => {
            Route::RenameProject { project }
        }
        ("POST", ["", "projects", project, "remove"]) if !project.is_empty() => {
            Route::RemoveProjectAndSessions { project }
        }
        ("DELETE", ["", "projects", project]) if !project.is_empty() => {
            Route::RemoveProject { project }
        }
        _ => Route::NotFound,
    }
}
pub(super) fn preset_token<'a>(
    body: &'a Value,
    preset: &ProviderPreset,
) -> Result<&'a str, &'static str> {
    match body_str(body, "api_token") {
        Some(token)
            if !token.is_empty()
                && token.len() <= nxa_config::MAX_CREDENTIAL_BYTES
                && !token.bytes().any(|byte| byte.is_ascii_control()) =>
        {
            Ok(token)
        }
        None | Some("") if preset.id == "ollama" => Ok("ollama"),
        _ => Err("enter a valid API key"),
    }
}
pub(super) fn body_str<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key)?.as_str()
}
/// Distinguishes an omitted update from explicitly clearing an override.
pub(super) fn optional_task_reasoning_effort(
    body: &Value,
) -> Result<Option<Option<nxa_core::ReasoningEffort>>, ()> {
    match body.get("task_reasoning_effort") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(value)) if value == "inherit" => Ok(Some(None)),
        Some(Value::String(value)) if value == "none" => {
            Ok(Some(Some(nxa_core::ReasoningEffort::Disabled)))
        }
        Some(Value::String(value)) if value == "low" => {
            Ok(Some(Some(nxa_core::ReasoningEffort::Low)))
        }
        Some(_) => Err(()),
    }
}
/// Parses optional provider/model/project selection fields without echoing
/// caller text in a diagnostic.
pub(super) fn selected_identities(body: &Value) -> Result<SelectedIdentities<'_>, Response> {
    let field = |key: &str| match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(()),
    };
    match (field("provider"), field("model"), field("project")) {
        (Ok(provider), Ok(model), Ok(project)) => Ok((provider, model, project)),
        _ => Err(error_response(400, "selected identity is invalid")),
    }
}
/// Parses the optional `delegation` request flag. Omitted keeps the default
/// (enabled when the host finds the session eligible).
pub(super) fn requested_delegation(body: &Value) -> Result<bool, Response> {
    match body.get("delegation") {
        None | Some(Value::Null) => Ok(true),
        Some(Value::Bool(enabled)) => Ok(*enabled),
        Some(_) => Err(error_response(400, "delegation must be a boolean")),
    }
}
/// Parses an optional positive `u32` update field.
///
/// `Ok(None)` means the field was omitted and the caller should preserve its
/// previous value; `Ok(Some(None))` means explicit JSON null cleared it.
pub(super) fn optional_positive_u32(body: &Value, key: &str) -> Result<Option<Option<u32>>, ()> {
    match body.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(value) => value
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
            .map(|value| Some(Some(value)))
            .ok_or(()),
    }
}
/// Parses a credential reference object without accepting any secret value.
pub(super) fn parse_credential(value: &Value) -> Option<CredentialRef> {
    let object = value.as_object()?;
    if object.len() != 1 {
        return None;
    }
    if let Some(var) = object.get("env").and_then(Value::as_str) {
        return CredentialRef::env_var(var).ok();
    }
    if let Some(provider) = object.get("stored").and_then(Value::as_str) {
        return CredentialRef::stored(provider).ok();
    }
    None
}
/// Reads an optional string selection field.
///
/// A field that is present but not a string is rejected instead of being
/// read as absent: `{"model": 12}` is a malformed selection, and treating it
/// as "no selection" would silently drop the caller's intent and dispatch an
/// unselected run.
pub(super) fn optional_text<'a>(body: &'a Value, key: &str) -> Result<Option<&'a str>, Response> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(error_response(400, "selection field is not text")),
    }
}
/// Resolves a submit request's optional `provider`/`model` fields against
/// the selection a session was bound to at creation.
///
/// An omitted field uses the binding, so the return value is the bound model
/// id whose use the terminal event records (or `None` when the session is
/// unbound or bound to a provider default). Any field that names something
/// other than the binding is refused (`400`): the session's adapter is fixed
/// at creation, so accepting a different value could only misattribute the
/// run.
pub(super) fn resolve_selection(
    bound_provider: Option<&str>,
    bound_model: Option<&str>,
    body: &Value,
) -> Result<Option<String>, Response> {
    let provider_field = optional_text(body, "provider")?;
    let model_field = optional_text(body, "model")?;
    let Some(bound_provider) = bound_provider else {
        return if provider_field.is_none() && model_field.is_none() {
            Ok(None)
        } else {
            Err(selection_mismatch())
        };
    };
    if provider_field.is_some_and(|requested| requested != bound_provider) {
        return Err(selection_mismatch());
    }
    match model_field {
        None => Ok(bound_model.map(str::to_owned)),
        Some(requested) if bound_model == Some(requested) => Ok(bound_model.map(str::to_owned)),
        Some(_) => Err(selection_mismatch()),
    }
}
/// The refusal for a submit selection that contradicts the session binding.
/// Static: no caller text is echoed, and the message names neither the
/// requested nor the bound identity.
pub(super) fn selection_mismatch() -> Response {
    error_response(400, "submit selection conflicts with the session binding")
}
pub(super) fn command_reply(reply: nxa_core::CommandResponse) -> Response {
    let status = crate::json::reply_status(reply.reply());
    let mut body = match reply.run() {
        Some(run) => {
            serde_json::json!({ "reply": crate::json::reply_name(reply.reply()), "run": run.as_str() })
        }
        None => serde_json::json!({ "reply": crate::json::reply_name(reply.reply()) }),
    };
    if let Some(object) = body.as_object_mut() {
        if reply.has_sessions() {
            object.insert(
                "sessions".to_owned(),
                serde_json::json!(
                    reply
                        .sessions()
                        .iter()
                        .map(|entry| serde_json::json!({
                            "session": entry.session.as_str(),
                            "logical_revision": entry.logical_revision,
                        }))
                        .collect::<Vec<_>>()
                ),
            );
        }
        if let Some(session) = reply.restored_session() {
            object.insert(
                "restored_session".to_owned(),
                serde_json::json!(session.as_str()),
            );
        }
    }
    json_response(status, body_json(body))
}
/// Serializes a JSON body.
pub(super) fn body_json(body: Value) -> Vec<u8> {
    serde_json::to_vec(&body).expect("API body encodes")
}
pub(super) fn project_save_error(error: crate::projects::ProjectError) -> Response {
    let status = match error.kind() {
        ProjectErrorKind::Invalid | ProjectErrorKind::Conflict => 409,
        ProjectErrorKind::Io => 500,
    };
    error_response(status, error.message())
}
pub(super) fn error_response(status: u16, message: &'static str) -> Response {
    json_response(status, json::error_body(message))
}
pub(super) fn json_response(status: u16, body: Vec<u8>) -> Response {
    Response::new(status, "application/json", body)
}
pub(super) fn json_value_response(status: u16, body: Value) -> Response {
    json_response(status, body_json(body))
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
pub(super) fn task_error_response(message: &'static str) -> Response {
    let status = if message.contains("unknown") || message.contains("expired") {
        404
    } else if message.contains("closed")
        || message.contains("inactive")
        || message.contains("revoked")
        || message.contains("unavailable")
    {
        409
    } else {
        400
    };
    error_response(status, message)
}
#[cfg(not(unix))]
pub(super) fn unavailable_on_windows() -> Response {
    error_response(
        501,
        "this feature is unavailable on the Windows native server",
    )
}
