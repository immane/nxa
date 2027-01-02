use super::*;

impl Server {
    /// Adds or replaces one provider profile and optionally stores its key.
    /// Responses contain the credential reference, not the key.
    pub(super) fn upsert_provider(&self, body: &Value) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        if body.get("preset").is_some() {
            return self.create_preset_provider(body);
        }
        let id = match body_str(body, "id") {
            Some(id) if !id.is_empty() => id.to_owned(),
            _ => return error_response(400, "provider id is invalid"),
        };
        let mut config = self.config.lock().expect("config lockable");
        let existing = config.provider(&id).cloned();
        let display_name = match body_str(body, "display_name") {
            Some(name) => name.to_owned(),
            None => match &existing {
                Some(profile) => profile.display_name.clone(),
                None => {
                    return error_response(400, "display name is invalid");
                }
            },
        };
        let adapter = match body_str(body, "adapter") {
            Some(value) => match AdapterKind::parse(value) {
                Ok(adapter) => adapter,
                Err(_) => return error_response(400, "adapter kind is invalid"),
            },
            None => match &existing {
                Some(profile) => profile.adapter,
                None => AdapterKind::Direct,
            },
        };
        let protocol = match body_str(body, "protocol") {
            Some(value) => match ProtocolKind::parse(value) {
                Ok(protocol) => protocol,
                Err(_) => {
                    return error_response(400, "provider protocol is invalid");
                }
            },
            None => match &existing {
                Some(profile) => profile.protocol,
                None => ProtocolKind::ChatCompletions,
            },
        };
        let endpoint = match body.get("endpoint") {
            None => existing
                .as_ref()
                .and_then(|profile| profile.endpoint.clone()),
            Some(Value::Null) => None,
            Some(Value::String(text)) if text.trim().is_empty() => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return error_response(400, "endpoint is invalid"),
        };
        let credential = match body.get("credential") {
            None => match &existing {
                Some(profile) => profile.credential.clone(),
                None => {
                    return error_response(400, "credential reference is invalid");
                }
            },
            Some(value) => match parse_credential(value) {
                Some(credential) => credential,
                None => {
                    return error_response(400, "credential reference is invalid");
                }
            },
        };
        let default_model = match body_str(body, "default_model") {
            Some(name) => name.to_owned(),
            None => match &existing {
                Some(profile) => profile.default_model.clone(),
                None => return error_response(400, "model name is invalid"),
            },
        };
        let context_window = match optional_positive_u32(body, "context_window_tokens") {
            Ok(Some(value)) => value,
            Ok(None) => existing.as_ref().and_then(|p| p.context_window_tokens),
            Err(_) => return error_response(400, "context window is invalid"),
        };
        let task_reasoning_effort = match optional_task_reasoning_effort(body) {
            Ok(Some(effort)) => effort,
            Ok(None) => existing
                .as_ref()
                .and_then(|profile| profile.task_reasoning_effort),
            Err(()) => {
                return error_response(400, "task reasoning effort is invalid");
            }
        };
        let enabled = match body.get("enabled") {
            None | Some(Value::Null) => existing.as_ref().is_none_or(|profile| profile.enabled),
            Some(Value::Bool(enabled)) => *enabled,
            Some(_) => {
                return error_response(400, "provider enabled flag is invalid");
            }
        };
        let api_token = match body.get("api_token") {
            None | Some(Value::Null) => None,
            Some(Value::String(value))
                if !value.is_empty()
                    && value.len() <= nxa_config::MAX_CREDENTIAL_BYTES
                    && !value.bytes().any(|byte| byte.is_ascii_control()) =>
            {
                Some(value.clone())
            }
            Some(_) => return error_response(400, "API token is invalid"),
        };
        if api_token.is_some()
            && !matches!(&credential, CredentialRef::Stored { provider } if provider == &id)
        {
            return error_response(
                400,
                "API token requires a stored credential reference for this provider",
            );
        }
        let profile = match ProviderProfile::new_with_protocol(
            id,
            display_name,
            adapter,
            protocol,
            endpoint,
            credential,
            default_model,
        ) {
            Ok(profile) => profile,
            Err(error) => return error_response(400, error.message()),
        };
        let mut profile = profile;
        profile.context_window_tokens = context_window;
        profile.task_reasoning_effort = task_reasoning_effort;
        profile.enabled = enabled;
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        if self.windows_config.is_some()
            && matches!(&profile.credential, CredentialRef::Stored { .. })
            && !nxa_openai::OpenAiProvider::from_profile(&profile, &profile.default_model)
                .is_ok_and(|adapter| adapter.allows_saved_key())
        {
            return error_response(
                400,
                "saved API keys require HTTPS or a literal loopback address",
            );
        }
        self.save_provider(&mut config, profile, api_token.as_deref(), false)
    }
    pub(super) fn save_provider(
        &self,
        config: &mut UserConfig,
        profile: ProviderProfile,
        api_token: Option<&str>,
        add_default: bool,
    ) -> Response {
        let provider_id = profile.id.as_str();
        if self.host_providers.contains_key(provider_id) {
            return error_response(409, "provider id conflicts with host provider");
        }
        let edit = |fresh: &mut UserConfig| -> Result<Option<String>, ConfigError> {
            if add_default {
                fresh.add_provider(profile.clone())?;
                nxa_config::presets::add_default_model(fresh, provider_id).map(Some)
            } else {
                fresh.upsert_provider(profile.clone())?;
                Ok(None)
            }
        };
        let response = |config: &UserConfig, model: Option<String>| {
            let mut result = summary(config);
            if let Some(id) = model {
                result["added_model"] = id.into();
            }
            json_response(200, body_json(result))
        };
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        if let Some(store) = &self.windows_config {
            let mut next = config.clone();
            let model = match edit(&mut next) {
                Ok(model) => model,
                Err(error) => return error_response(400, error.message()),
            };
            if let Err(error) =
                store.update(config, &next, api_token.map(|token| (provider_id, token)))
            {
                return error_response(500, error.message());
            }
            *config = next;
            return response(config, model);
        }
        let Some(path) = self.config_path.as_deref() else {
            let mut next = config.clone();
            let model = match edit(&mut next) {
                Ok(model) => model,
                Err(error) => return error_response(400, error.message()),
            };
            if let Some(token) = api_token
                && self.credentials_path().is_none_or(|path| {
                    store_stored_credential_at(&path, provider_id, token).is_err()
                })
            {
                return error_response(500, "API token could not be saved");
            }
            *config = next;
            return response(config, model);
        };
        match nxa_config::store::update_with_stored_key(
            path,
            config,
            api_token.map(|token| (provider_id, token)),
            edit,
        ) {
            Ok(model) => response(config, model),
            Err(UpdateError::Edit(error)) => error_response(400, error.message()),
            Err(UpdateError::Save(error)) => error_response(500, error.message()),
            Err(_) => error_response(500, "configuration could not be saved"),
        }
    }
    pub(super) fn create_preset_provider(&self, body: &Value) -> Response {
        let Some(preset) = body_str(body, "preset").and_then(provider_preset) else {
            return error_response(400, "unknown provider preset");
        };
        let token = match preset_token(body, &preset) {
            Ok(token) => token,
            Err(message) => return error_response(400, message),
        };
        let Some(model) = body_str(body, "default_model").filter(|model| !model.trim().is_empty())
        else {
            return error_response(400, "choose a default API model ID");
        };
        let mut config = self.config.lock().expect("config lockable");
        let id = preset.provider_id(&config);
        let credential = CredentialRef::stored(&id).expect("generated provider id is valid");
        let profile = match ProviderProfile::new_with_protocol(
            id,
            preset.name,
            AdapterKind::Direct,
            preset.protocol,
            Some(preset.endpoint.to_owned()),
            credential,
            model,
        ) {
            Ok(profile) => profile,
            Err(error) => return error_response(400, error.message()),
        };
        self.save_provider(&mut config, profile, Some(token), true)
    }
    pub(super) fn model_catalog(&self, body: &Value) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        let catalog = match (body_str(body, "preset"), body_str(body, "provider")) {
            (Some(id), None) if id == nxa_config::presets::FREE.id => {
                if body.get("api_token").is_some() {
                    return error_response(400, "Free does not accept API keys");
                }
                nxa_openai::preset_models(nxa_config::presets::FREE, "")
            }
            (Some(id), None) => {
                let Some(preset) = provider_preset(id) else {
                    return error_response(400, "unknown provider preset");
                };
                let token = match preset_token(body, &preset) {
                    Ok(token) => token,
                    Err(message) => return error_response(400, message),
                };
                nxa_openai::preset_models(preset, token)
            }
            (None, Some(id)) if body.get("api_token").is_none() => {
                let config = self.config.lock().expect("config lockable");
                let Some(profile) = config.provider(id).filter(|profile| profile.enabled) else {
                    return error_response(404, "provider is unknown or disabled");
                };
                let Some(endpoint) = profile
                    .endpoint
                    .as_deref()
                    .filter(|_| profile.adapter == AdapterKind::Direct)
                else {
                    return error_response(400, "this provider has no direct model directory");
                };
                let adapter = match nxa_openai::OpenAiProvider::new_for_protocol(
                    endpoint,
                    profile.credential.clone(),
                    "catalog",
                    profile.protocol,
                ) {
                    Ok(adapter) => adapter,
                    Err(_) => {
                        return error_response(400, "provider endpoint is invalid");
                    }
                };
                let token = match self.resolve_provider_credential(&config, &profile.credential) {
                    Ok(token) => token,
                    Err(_) if adapter.is_ollama_endpoint() => String::new(),
                    Err(_) => {
                        return error_response(422, "provider credential is unavailable");
                    }
                };
                drop(config);
                adapter.list_models(&token)
            }
            _ => {
                return error_response(400, "select a preset or a saved provider");
            }
        };
        match catalog {
            Ok(models) => json_response(200, body_json(serde_json::json!({ "models": models }))),
            Err(error) => {
                use nxa_core::ErrorCategory::*;
                let status = match error.category() {
                    Authentication => 422, // Only local server auth uses 401.
                    UnsupportedCapability => 400,
                    Timeout => 504,
                    RateLimited => 429,
                    _ => 502,
                };
                json_response(
                    status,
                    body_json(serde_json::json!({ "error": error.message() })),
                )
            }
        }
    }
    /// Removes a provider and, when it owned a stored credential, the
    /// corresponding secret. Models still referencing it are a conflict.
    pub(super) fn remove_provider(&self, id: &str) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        let mut config = self.config.lock().expect("config lockable");
        let stored = match self.apply_config_edit(&mut config, &|fresh| {
            let stored = matches!(
                fresh.provider(id).map(|profile| &profile.credential),
                Some(CredentialRef::Stored { provider }) if provider == id
            );
            fresh.remove_provider(id).map(|()| stored)
        }) {
            Ok(stored) => stored,
            Err(UpdateError::Edit(error)) => {
                let status = match error.message() {
                    "provider is still referenced by a model" => 409,
                    "provider is unknown" => 404,
                    _ => 400,
                };
                return error_response(status, error.message());
            }
            Err(_) => {
                return error_response(500, "configuration could not be saved");
            }
        };
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        if self.windows_config.is_some() {
            return json_response(200, body_json(summary(&config)));
        }
        if stored
            && let Some(path) = self.credentials_path()
            && remove_stored_credential_at(&path, id).is_err()
        {
            return error_response(
                500,
                "provider was removed but its stored credential could not be removed",
            );
        }
        json_response(200, body_json(summary(&config)))
    }
    /// Adds or replaces one selectable model. Omitted optional fields keep
    /// their previous values, so a form edit cannot silently discard limits.
    pub(super) fn upsert_model(&self, original: Option<&str>, body: &Value) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        let automatic = body.get("id").is_none() && original.is_none();
        let requested = body_str(body, "id").filter(|id| !id.is_empty());
        if !automatic && requested.is_none() {
            return error_response(400, "model id is invalid");
        }
        let mut config = self.config.lock().expect("config lockable");
        let result = self.apply_config_edit(&mut config, &|fresh| {
            let id = match requested {
                Some(id) => id.to_owned(),
                None => {
                    let name = body_str(body, "name")
                        .filter(|name| !name.trim().is_empty())
                        .ok_or("enter an API model ID")?;
                    let provider = body_str(body, "provider").ok_or("model provider is unknown")?;
                    if fresh
                        .models()
                        .iter()
                        .any(|model| model.provider == provider && model.name == name)
                    {
                        return Err("this API model is already added for the provider");
                    }
                    available_id(name, |id| fresh.model(id).is_some())
                }
            };
            let existing = fresh.model(original.unwrap_or(&id)).cloned();
            if original.is_some() && existing.is_none() {
                return Err("model is unknown");
            }
            if original.is_some_and(|original| original != id) && fresh.model(&id).is_some() {
                return Err("model id is already registered");
            }
            let provider = match body_str(body, "provider") {
                Some(provider) => provider.to_owned(),
                None => match &existing {
                    Some(entry) => entry.provider.clone(),
                    None => return Err("model provider is unknown"),
                },
            };
            let name = match body.get("name") {
                None => existing.as_ref().map_or(id.as_str(), |entry| {
                    if entry.name == entry.id {
                        id.as_str()
                    } else {
                        entry.name.as_str()
                    }
                }),
                Some(Value::Null) => id.as_str(),
                Some(Value::String(name)) if name.trim().is_empty() => id.as_str(),
                Some(Value::String(name)) => name.as_str(),
                _ => return Err("model name is invalid"),
            };
            let context_window = match optional_positive_u32(body, "context_window_tokens") {
                Ok(Some(value)) => value,
                Ok(None) => existing.as_ref().and_then(|m| m.context_window_tokens),
                Err(_) => return Err("context window is invalid"),
            };
            let max_output = match optional_positive_u32(body, "max_output_tokens") {
                Ok(Some(value)) => value,
                Ok(None) => existing.as_ref().and_then(|m| m.max_output_tokens),
                Err(_) => return Err("max output tokens is invalid"),
            };
            let task_reasoning_effort = match optional_task_reasoning_effort(body) {
                Ok(Some(effort)) => effort,
                Ok(None) => existing
                    .as_ref()
                    .and_then(|entry| entry.task_reasoning_effort),
                Err(()) => return Err("task reasoning effort is invalid"),
            };
            let entry =
                ModelEntry::new(id.as_str(), provider, name).map_err(|error| error.message())?;
            let mut entry = entry;
            entry.context_window_tokens = context_window;
            entry.max_output_tokens = max_output;
            entry.task_reasoning_effort = task_reasoning_effort;
            entry.context_management = existing.and_then(|entry| entry.context_management);
            if let Some(original) = original {
                fresh.edit_model(original, entry)
            } else {
                fresh.upsert_model(entry)
            }
            .map_err(|error| error.message())?;
            Ok(id)
        });
        match result {
            Ok(id) => {
                let mut result = summary(&config);
                if automatic {
                    result["added_model"] = id.into();
                }
                json_response(200, body_json(result))
            }
            Err(UpdateError::Edit(message)) => {
                let status = match message {
                    "model is unknown" => 404,
                    "model id is already registered"
                    | "this API model is already added for the provider" => 409,
                    _ => 400,
                };
                error_response(status, message)
            }
            Err(_) => error_response(500, "configuration could not be saved"),
        }
    }
    pub(super) fn remove_model(&self, id: &str) -> Response {
        if self.auth_token.is_none() {
            return error_response(503, "server authentication is not configured");
        }
        let mut config = self.config.lock().expect("config lockable");
        match self.apply_config_edit(&mut config, &|fresh| fresh.remove_model_and_references(id)) {
            Ok(()) => json_response(200, body_json(summary(&config))),
            Err(UpdateError::Edit(_)) => error_response(404, "model is unknown"),
            Err(_) => error_response(500, "configuration could not be saved"),
        }
    }
    /// Adds a favourite model and persists it. An unknown model is invalid
    /// input (`400`) and a full list is a conflict (`409`), matching the
    /// distinctions the configuration model already draws.
    pub(super) fn add_favourite(&self, body: &Value) -> Response {
        let id = match body_str(body, "id") {
            Some(id) => id.to_owned(),
            None => {
                return error_response(400, "favourite identity is invalid");
            }
        };
        let mut config = self.config.lock().expect("config lockable");
        match self.apply_config_edit(&mut config, &|fresh| fresh.add_favourite(&id)) {
            Ok(()) => json_response(200, Self::favourites_body(&config)),
            Err(UpdateError::Edit(error)) if error.message() == "favourite list is full" => {
                error_response(409, "favourite list is full")
            }
            Err(UpdateError::Edit(error)) => error_response(400, error.message()),
            Err(_) => error_response(500, "configuration could not be saved"),
        }
    }
    /// Removes a favourite model and persists it. An id that is not a
    /// favourite is a missing target (`404`); the model itself may still
    /// exist, which is why this is not the same refusal as `add_favourite`.
    pub(super) fn remove_favourite(&self, model: &str) -> Response {
        let mut config = self.config.lock().expect("config lockable");
        match self.apply_config_edit(&mut config, &|fresh| fresh.remove_favourite(model)) {
            Ok(()) => json_response(200, Self::favourites_body(&config)),
            Err(UpdateError::Edit(_)) => error_response(404, "favourite is unknown"),
            Err(_) => error_response(500, "configuration could not be saved"),
        }
    }
    /// Builds the response body for a favourites change: the resulting
    /// list in admission order. A `200` means the change is live in memory
    /// and reached the file; a `500` means it is live in memory only.
    pub(super) fn favourites_body(config: &UserConfig) -> Vec<u8> {
        body_json(serde_json::json!({ "favourites": config.favourites() }))
    }
}
