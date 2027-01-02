use super::*;

/// The safe view a terminal client receives. Only presentation identities and
/// preferences are copied: never a credential value, reference, or endpoint.
pub(super) fn config_snapshot(state: &ConfigState) -> nxa_wire::ConfigSnapshot {
    nxa_wire::ConfigSnapshot {
        models: state
            .config
            .models()
            .iter()
            .map(|entry| nxa_wire::ConfigModel {
                id: entry.id.clone(),
                provider: entry.provider.clone(),
                name: entry.name.clone(),
                context_window_tokens: entry.context_window_tokens,
                max_output_tokens: entry.max_output_tokens,
                task_reasoning_effort: entry.task_reasoning_effort.map(|e| e.as_str().to_owned()),
            })
            .collect(),
        providers: state
            .config
            .providers()
            .iter()
            .map(|profile| nxa_wire::ConfigProvider {
                id: profile.id.clone(),
                display_name: profile.display_name.clone(),
                enabled: profile.enabled,
            })
            .collect(),
        favourites: state.config.favourites().to_vec(),
        recent: state.config.recent().to_vec(),
        modes: state
            .config
            .modes()
            .iter()
            .map(|mode| nxa_wire::ConfigMode {
                id: mode.id.clone(),
                label: mode.label.clone(),
                read_only: mode.read_only,
            })
            .collect(),
        default_mode: state.config.default_mode().map(str::to_owned),
        show_reasoning: state.config.show_reasoning(),
        revision: state.revision,
    }
}
pub(super) fn config_reply(
    id: &str,
    state: &ConfigState,
    outcome: CommandReply,
    error: Option<WireError>,
) -> Value {
    reply(
        id,
        outcome,
        error,
        Some(nxa_wire::encode_config_snapshot(&config_snapshot(state))),
    )
}
pub(super) fn config_rejected(
    id: &str,
    state: &ConfigState,
    category: ErrorCategory,
    code: &'static str,
    message: &'static str,
) -> Value {
    config_reply(
        id,
        state,
        CommandReply::Rejected,
        Some(static_error(
            category,
            code,
            message,
            RetryGuidance::DoNotRetry,
        )),
    )
}
pub(super) fn config_get(shared: &Arc<Shared>, id: &str) -> Value {
    let state = shared.config.lock().expect("configuration lockable");
    config_reply(id, &state, CommandReply::Accepted, None)
}
pub(super) fn config_reload(shared: &Arc<Shared>, id: &str) -> Value {
    let mut state = shared.config.lock().expect("configuration lockable");
    let loaded = match &shared.config_path {
        Some(path) => nxa_config::load(path),
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        None if shared.tools_root.is_some() => nxa_config::WindowsConfigStore::open_for_project(
            shared.tools_root.as_deref().expect("checked project"),
        )
        .and_then(|store| store.load()),
        None => Ok(None),
    };
    let Ok(Some(config)) = loaded else {
        return config_rejected(
            id,
            &state,
            ErrorCategory::StorageFailure,
            "config-reload-failed",
            "configuration could not be reloaded",
        );
    };
    if config != state.config {
        state.config = config;
        state.revision += 1;
    }
    config_reply(id, &state, CommandReply::Accepted, None)
}
pub(super) fn config_record_use(shared: &Arc<Shared>, id: &str, model: &str) -> Value {
    edit_config(shared, id, |config| config.record_use(model))
}
pub(super) fn config_set_show_reasoning(shared: &Arc<Shared>, id: &str, show: bool) -> Value {
    edit_config(shared, id, |config| {
        config.set_show_reasoning(show);
        Ok(())
    })
}
pub(super) fn edit_config(
    shared: &Arc<Shared>,
    id: &str,
    edit: impl Fn(&mut UserConfig) -> Result<(), ConfigError>,
) -> Value {
    let mut state = shared.config.lock().expect("configuration lockable");
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let save_project_config = shared.config_path.is_none();
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        any(test, feature = "testing")
    ))]
    let save_project_config = save_project_config && !shared.scripted_provider;
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    if save_project_config && let Some(root) = &shared.tools_root {
        let mut next = state.config.clone();
        let outcome = edit(&mut next)
            .map_err(|_| ConfigApplyError::UnknownModel)
            .and_then(|()| {
                if next != state.config {
                    nxa_config::WindowsConfigStore::open_for_project(root)
                        .and_then(|store| store.update(&state.config, &next, None))
                        .map_err(|_| ConfigApplyError::SaveFailed)?;
                    state.config = next;
                    state.revision += 1;
                }
                Ok(())
            });
        return config_change_reply(id, &state, outcome);
    }
    let outcome = change_config(&mut state, shared.config_path.as_deref(), edit);
    config_change_reply(id, &state, outcome)
}
pub(super) fn config_change_reply(
    id: &str,
    state: &ConfigState,
    outcome: Result<(), ConfigApplyError>,
) -> Value {
    match outcome {
        Ok(()) => config_reply(id, state, CommandReply::Accepted, None),
        Err(ConfigApplyError::UnknownModel) => config_rejected(
            id,
            state,
            ErrorCategory::InvalidInput,
            "unknown-model",
            "selected model is unknown",
        ),
        Err(ConfigApplyError::SaveFailed) => config_rejected(
            id,
            state,
            ErrorCategory::StorageFailure,
            "config-save-failed",
            "configuration could not be saved",
        ),
    }
}
/// Applies one validated change under the document lock. With a path, the D4
/// update re-reads the latest file, applies the change, and saves atomically
/// so a concurrent external edit survives. A save-stage failure keeps the
/// edited in-memory document, matching the in-process TUI. A lock failure also
/// keeps the validated change in memory, because the document is still
/// readable but cannot be written.
pub(super) fn change_config(
    state: &mut ConfigState,
    path: Option<&Path>,
    edit: impl Fn(&mut UserConfig) -> Result<(), ConfigError>,
) -> Result<(), ConfigApplyError> {
    let before = state.config.clone();
    let result = match path {
        None => edit(&mut state.config).map_err(|_| ConfigApplyError::UnknownModel),
        Some(path) => {
            // Validate against a copy first: a lock failure never reaches the
            // edit closure, yet the caller still observes the accepted change.
            let mut validated = state.config.clone();
            if edit(&mut validated).is_err() {
                return Err(ConfigApplyError::UnknownModel);
            }
            match nxa_config::update(path, &mut state.config, edit) {
                Ok(()) => Ok(()),
                Err(UpdateError::Edit(_)) => Err(ConfigApplyError::UnknownModel),
                Err(UpdateError::Save(_) | UpdateError::Load(_)) => {
                    Err(ConfigApplyError::SaveFailed)
                }
                Err(UpdateError::Lock(_)) => {
                    state.config = validated;
                    Err(ConfigApplyError::SaveFailed)
                }
            }
        }
    };
    if state.config != before {
        state.revision += 1;
    }
    result
}
pub(super) fn stale_reply(id: &str, message: &'static str) -> Value {
    reply(
        id,
        CommandReply::StaleOrUnknownTarget,
        Some(static_error(
            ErrorCategory::InvalidInput,
            "unknown-target",
            message,
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}
pub(super) fn response_reply(
    id: &str,
    response: nxa_core::CommandResponse,
    result: Option<Value>,
) -> Value {
    let result = if response.reply() == CommandReply::Accepted {
        result
    } else {
        None
    };
    reply(
        id,
        response.reply(),
        response.error().map(WireError::from_agent_error),
        result,
    )
}
pub(super) fn reply(
    id: &str,
    reply: CommandReply,
    error: Option<WireError>,
    result: Option<Value>,
) -> Value {
    encode(&Frame::Reply {
        id: id.to_owned(),
        reply,
        error,
        result,
    })
}
pub(super) fn rejected(
    id: &str,
    category: ErrorCategory,
    code: &'static str,
    message: &'static str,
) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            category,
            code,
            message,
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}
pub(super) fn static_error(
    category: ErrorCategory,
    code: &'static str,
    message: &'static str,
    retry: RetryGuidance,
) -> WireError {
    WireError {
        category,
        code: code.to_owned(),
        message: Some(message.to_owned()),
        retry,
    }
}
pub(super) async fn send_control(context: &Context, value: Value) {
    let _ = context.control.send(WriterMsg::Frame(value)).await;
}
