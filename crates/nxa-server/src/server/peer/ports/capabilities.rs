use super::*;

pub(super) fn parse_config(config: &Value) -> Result<ParsedConfig, &'static str> {
    const BAD: &str = "peer port configuration is invalid";
    let root = config.as_object().ok_or(BAD)?;
    if only_allowed_keys(root, &[], &["provider", "tools"]).is_none() {
        return Err(BAD);
    }
    let provider = match root.get("provider") {
        Some(value) => Some(parse_provider_config(value)?),
        None => None,
    };
    let tools = match root.get("tools") {
        Some(value) => Some(parse_tools_config(value)?),
        None => None,
    };
    Ok(ParsedConfig { provider, tools })
}
pub(super) fn parse_provider_config(value: &Value) -> Result<ProviderConfig, &'static str> {
    const BAD: &str = "peer provider configuration is invalid";
    let object = value.as_object().ok_or(BAD)?;
    if only_allowed_keys(object, &["id", "model"], &["timeout_ms"]).is_none() {
        return Err(BAD);
    }
    let id = object.get("id").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_provider_id(id) {
        return Err("peer provider id is invalid");
    }
    let model = object.get("model").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_model_binding(model) {
        return Err("peer provider model is invalid");
    }
    let timeout = parse_timeout(object.get("timeout_ms"))?;
    Ok(ProviderConfig {
        id: id.to_owned(),
        model: model.to_owned(),
        timeout,
    })
}
pub(super) fn parse_tools_config(value: &Value) -> Result<ToolsConfig, &'static str> {
    const BAD: &str = "peer tool configuration is invalid";
    let object = value.as_object().ok_or(BAD)?;
    if only_allowed_keys(object, &["backend", "entries"], &["timeout_ms"]).is_none() {
        return Err(BAD);
    }
    let backend = object.get("backend").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_backend_label(backend) {
        return Err("peer tool backend label is invalid");
    }
    let timeout = parse_timeout(object.get("timeout_ms"))?;
    let entries = object.get("entries").and_then(Value::as_array).ok_or(BAD)?;
    if entries.is_empty() || entries.len() > MAX_CONFIG_TOOLS {
        return Err("peer tool entries are invalid");
    }
    let mut parsed = Vec::with_capacity(entries.len());
    let mut seen = HashSet::with_capacity(entries.len());
    for entry in entries {
        let tool = parse_tool_config(entry)?;
        if !seen.insert(tool.spec.id().name().to_owned()) {
            return Err("peer tool ids must be unique");
        }
        parsed.push(tool);
    }
    Ok(ToolsConfig {
        backend: backend.to_owned(),
        timeout,
        entries: parsed,
    })
}
pub(super) fn parse_tool_config(value: &Value) -> Result<ToolConfig, &'static str> {
    const BAD: &str = "peer tool configuration is invalid";
    let object = value.as_object().ok_or(BAD)?;
    if only_allowed_keys(
        object,
        &["id", "description", "input_schema", "access", "capability"],
        &[],
    )
    .is_none()
    {
        return Err(BAD);
    }
    let id = object.get("id").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_tool_name(id) {
        return Err("peer tool id is invalid");
    }
    let description = object
        .get("description")
        .and_then(Value::as_str)
        .ok_or(BAD)?;
    let schema = object
        .get("input_schema")
        .filter(|value| value.is_object())
        .ok_or(BAD)?;
    let schema_json = serde_json::to_string(schema).map_err(|_| BAD)?;
    let spec = ToolSpec::new(
        ToolId::new(id, M0_REVISION).map_err(|_| BAD)?,
        description,
        schema_json,
    )
    .map_err(|_| BAD)?;
    let access = match object.get("access").and_then(Value::as_str) {
        Some("read") => ToolAccess::Read,
        Some("mutation") => ToolAccess::Mutation,
        Some("process") => ToolAccess::Process,
        _ => return Err("peer tool requires an explicit access classification"),
    };
    let capability = object
        .get("capability")
        .and_then(Value::as_str)
        .and_then(Capability::parse)
        .ok_or("peer tool capability is invalid")?;
    Ok(ToolConfig {
        spec,
        access,
        capability,
    })
}
pub(super) fn parse_timeout(value: Option<&Value>) -> Result<Duration, &'static str> {
    match value {
        None => Ok(Duration::from_millis(DEFAULT_TIMEOUT_MS)),
        Some(value) => {
            let millis = value.as_u64().ok_or("peer port timeout is invalid")?;
            if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&millis) {
                return Err("peer port timeout is invalid");
            }
            Ok(Duration::from_millis(millis))
        }
    }
}
pub(super) fn valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_PROVIDER_ID_LEN
        && !id.starts_with('@')
        && !id.chars().any(char::is_control)
}
pub(super) fn valid_model_binding(model: &str) -> bool {
    !model.is_empty() && model.len() <= MAX_MODEL_LEN && !model.chars().any(char::is_control)
}
pub(super) fn valid_backend_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= MAX_BACKEND_LABEL_LEN
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}
pub(super) fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TOOL_NAME_LEN
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
pub(super) fn valid_opaque_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_OPAQUE_ID_LEN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
pub(super) fn action_payload(action: &str, field: &str, value: Value) -> Value {
    let mut payload = Map::with_capacity(2);
    payload.insert("action".to_owned(), Value::String(action.to_owned()));
    payload.insert(field.to_owned(), value);
    Value::Object(payload)
}
pub(super) fn validate_close(value: &Value, field: &str, expected: &str) -> Result<(), AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &[field, "closed"], &[]).ok_or_else(invalid)?;
    if string_field(object, field)? != expected
        || object.get("closed").and_then(Value::as_bool) != Some(true)
    {
        return Err(invalid());
    }
    Ok(())
}
