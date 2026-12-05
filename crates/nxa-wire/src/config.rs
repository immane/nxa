//! Safe configuration snapshot exchanged by `config.*` operations.
//!
//! The snapshot carries only what the terminal client needs to build its model
//! picker and presentation preferences. It never contains credential values,
//! credential references, or provider endpoints.

use serde_json::{Map, Value, json};

use crate::envelope::{
    DecodeError, optional_str, optional_u64, required_bool, required_str, required_u64,
};

/// One selectable model entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigModel {
    /// Model identity used by favourites, recents, and the picker.
    pub id: String,
    /// Owning provider identity.
    pub provider: String,
    /// Vendor model name.
    pub name: String,
    /// Configured context limit, if any.
    pub context_window_tokens: Option<u32>,
    /// Optional task-generation cap, if any.
    pub max_output_tokens: Option<u32>,
    /// Optional task-request effort label (`none` or `low`).
    pub task_reasoning_effort: Option<String>,
}

/// One provider identity without credentials or routing details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProvider {
    /// Provider identity.
    pub id: String,
    /// Human-readable label.
    pub display_name: String,
    /// Whether new sessions may select this provider.
    pub enabled: bool,
}

/// One custom agent mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigMode {
    /// Mode identity.
    pub id: String,
    /// Human-readable label.
    pub label: String,
    /// True when the runtime denies confirmation-required tools.
    pub read_only: bool,
}

/// Safe configuration view for one terminal client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSnapshot {
    /// Model entries in admission order.
    pub models: Vec<ConfigModel>,
    /// Provider identities in admission order.
    pub providers: Vec<ConfigProvider>,
    /// Favourite model ids.
    pub favourites: Vec<String>,
    /// Recently used model ids, most-recent-first.
    pub recent: Vec<String>,
    /// Custom modes; the built-in `plan` and `build` modes are excluded.
    pub modes: Vec<ConfigMode>,
    /// Configured default mode id, if any.
    pub default_mode: Option<String>,
    /// Whether the terminal reveals provider-returned reasoning.
    pub show_reasoning: bool,
    /// Child-local revision, incremented whenever the in-memory document changes.
    pub revision: u64,
}

/// Encodes one snapshot without any secret-bearing field.
#[must_use]
pub fn encode_config_snapshot(snapshot: &ConfigSnapshot) -> Value {
    let models = snapshot
        .models
        .iter()
        .map(|model| {
            let mut object = Map::new();
            object.insert("id".to_owned(), json!(model.id));
            object.insert("provider".to_owned(), json!(model.provider));
            object.insert("name".to_owned(), json!(model.name));
            object.insert(
                "context_window_tokens".to_owned(),
                model.context_window_tokens.map_or(Value::Null, Value::from),
            );
            object.insert(
                "max_output_tokens".to_owned(),
                model.max_output_tokens.map_or(Value::Null, Value::from),
            );
            if let Some(effort) = &model.task_reasoning_effort {
                object.insert("task_reasoning_effort".to_owned(), json!(effort));
            }
            Value::Object(object)
        })
        .collect();
    let providers = snapshot
        .providers
        .iter()
        .map(|provider| {
            json!({
                "id": provider.id,
                "display_name": provider.display_name,
                "enabled": provider.enabled,
            })
        })
        .collect();
    let modes = snapshot
        .modes
        .iter()
        .map(|mode| {
            json!({
                "id": mode.id,
                "label": mode.label,
                "read_only": mode.read_only,
            })
        })
        .collect();
    let mut object = Map::new();
    object.insert("models".to_owned(), Value::Array(models));
    object.insert("providers".to_owned(), Value::Array(providers));
    object.insert("favourites".to_owned(), json!(snapshot.favourites));
    object.insert("recent".to_owned(), json!(snapshot.recent));
    object.insert("modes".to_owned(), Value::Array(modes));
    if let Some(default_mode) = &snapshot.default_mode {
        object.insert("default_mode".to_owned(), json!(default_mode));
    }
    object.insert("show_reasoning".to_owned(), json!(snapshot.show_reasoning));
    object.insert("revision".to_owned(), json!(snapshot.revision));
    Value::Object(object)
}

/// Decodes a snapshot produced by [`encode_config_snapshot`].
pub fn decode_config_snapshot(value: &Value) -> Result<ConfigSnapshot, DecodeError> {
    let object = value
        .as_object()
        .ok_or(DecodeError::InvalidField("config"))?;
    let models = object_array(object, "models")?
        .into_iter()
        .map(decode_model)
        .collect::<Result<Vec<_>, _>>()?;
    let providers = object_array(object, "providers")?
        .into_iter()
        .map(decode_provider)
        .collect::<Result<Vec<_>, _>>()?;
    let modes = object_array(object, "modes")?
        .into_iter()
        .map(decode_mode)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ConfigSnapshot {
        models,
        providers,
        favourites: string_array(object, "favourites")?,
        recent: string_array(object, "recent")?,
        modes,
        default_mode: optional_str(object, "default_mode")?.map(str::to_owned),
        show_reasoning: required_bool(object, "show_reasoning")?,
        revision: required_u64(object, "revision")?,
    })
}

fn decode_model(object: &Map<String, Value>) -> Result<ConfigModel, DecodeError> {
    Ok(ConfigModel {
        id: required_str(object, "id")?.to_owned(),
        provider: required_str(object, "provider")?.to_owned(),
        name: required_str(object, "name")?.to_owned(),
        context_window_tokens: optional_u32(object, "context_window_tokens")?,
        max_output_tokens: optional_u32(object, "max_output_tokens")?,
        task_reasoning_effort: optional_str(object, "task_reasoning_effort")?.map(str::to_owned),
    })
}

fn decode_provider(object: &Map<String, Value>) -> Result<ConfigProvider, DecodeError> {
    Ok(ConfigProvider {
        id: required_str(object, "id")?.to_owned(),
        display_name: required_str(object, "display_name")?.to_owned(),
        enabled: required_bool(object, "enabled")?,
    })
}

fn decode_mode(object: &Map<String, Value>) -> Result<ConfigMode, DecodeError> {
    Ok(ConfigMode {
        id: required_str(object, "id")?.to_owned(),
        label: required_str(object, "label")?.to_owned(),
        read_only: required_bool(object, "read_only")?,
    })
}

fn optional_u32(map: &Map<String, Value>, field: &'static str) -> Result<Option<u32>, DecodeError> {
    optional_u64(map, field)?
        .map(|value| u32::try_from(value).map_err(|_| DecodeError::InvalidField(field)))
        .transpose()
}

fn object_array<'a>(
    map: &'a Map<String, Value>,
    field: &'static str,
) -> Result<Vec<&'a Map<String, Value>>, DecodeError> {
    let values = map
        .get(field)
        .and_then(Value::as_array)
        .ok_or(DecodeError::MissingField(field))?;
    values
        .iter()
        .map(|value| value.as_object().ok_or(DecodeError::InvalidField(field)))
        .collect()
}

fn string_array(map: &Map<String, Value>, field: &'static str) -> Result<Vec<String>, DecodeError> {
    let values = map
        .get(field)
        .and_then(Value::as_array)
        .ok_or(DecodeError::MissingField(field))?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(DecodeError::InvalidField(field))
        })
        .collect()
}
