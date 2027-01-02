//! Layered operational settings for frontends and live providers.
//!
//! These settings are separate from the user-owned provider/model document so
//! frontend saves cannot flatten a system base file or its overlays.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nxa_core::{LIST_ENTRY_LIMIT, Limits, SEARCH_FILE_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::store::{ConfigError, MAX_DOCUMENT_BYTES, invalid, parse_document};
use crate::tui_settings::TuiSettings;

const SETTINGS_REVISION: u64 = 1;
const BASE_CONFIG_PATH: &str = "/etc/nxa/base.jsonc";

/// Execution backend selected by startup configuration or a command-line flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    Local,
    Container,
}

/// Server's default tool registration mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerToolsMode {
    /// No workspace tools or operator project catalog.
    #[serde(rename = "none")]
    Disabled,
    Real,
}

/// Operator-selected local execution authorization mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Strict,
    Development,
    Unrestricted,
}

impl PermissionMode {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Development => "development",
            Self::Unrestricted => "unrestricted",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "strict" => Some(Self::Strict),
            "development" => Some(Self::Development),
            "unrestricted" => Some(Self::Unrestricted),
            _ => None,
        }
    }
}

/// Existing command-line startup defaults, without credentials or policy bypasses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default = "LaunchSettings::empty", deny_unknown_fields)]
pub struct LaunchSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict_tools: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_tools: Option<ServerToolsMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_store: Option<String>,
    /// Name of the environment variable containing the bearer token, never the token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_token_env: Option<String>,
}

impl Default for LaunchSettings {
    fn default() -> Self {
        Self {
            execution: Some(ExecutionMode::Local),
            strict_tools: Some(false),
            tools_root: None,
            server_port: Some(8471),
            server_tools: Some(ServerToolsMode::Disabled),
            session_store: None,
            auth_token_env: None,
        }
    }
}

impl LaunchSettings {
    fn empty() -> Self {
        Self {
            execution: None,
            strict_tools: None,
            tools_root: None,
            server_port: None,
            server_tools: None,
            session_store: None,
            auth_token_env: None,
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        for path in [self.tools_root.as_deref(), self.session_store.as_deref()] {
            if path.is_some_and(|value| {
                value.is_empty() || value.len() > 4096 || value.bytes().any(|byte| byte == 0)
            }) {
                return Err(invalid("startup path is invalid"));
            }
        }
        if self.auth_token_env.as_deref().is_some_and(|name| {
            name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        }) {
            return Err(invalid(
                "authentication environment variable name is invalid",
            ));
        }
        Ok(())
    }
}

/// Selects the established frontend budget profile. Defaults match current
/// TUI and ordinary-server behavior exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsProfile {
    /// Interactive local coding sessions.
    Tui,
    /// Ordinary loopback server sessions.
    Server,
    /// Benchmark execution defaults; external files use the ordinary schema.
    Benchmark,
}

impl SettingsProfile {
    /// Returns the built-in runtime budgets without loading configuration files.
    #[must_use]
    pub fn default_limits(self) -> Limits {
        self.defaults().limits
    }

    fn key(self) -> &'static str {
        match self {
            Self::Tui => "tui",
            Self::Server => "server",
            Self::Benchmark => "server",
        }
    }

    fn defaults(self) -> EffectiveSettings {
        benchmark_defaults()
    }
}

fn benchmark_defaults() -> EffectiveSettings {
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 500;
    limits.max_tool_calls_per_run = 4_096;
    limits.max_tool_calls_per_turn = 64;
    limits.run_duration = Limits::M0_TEST_MAX_DURATION;
    limits.per_tool_timeout = Duration::from_secs(60 * 60);
    limits.retained_context_items = 8_192;
    limits.max_arg_assembly_bytes = Limits::DEFAULT_ARG_ASSEMBLY_BYTES;
    EffectiveSettings {
        limits,
        provider: ProviderSettings::default(),
        server: ServerSettings::default(),
        tools: ToolsSettings::default(),
        launch: LaunchSettings::default(),
        tui: TuiSettings::default(),
        legacy_strict_tools_required: false,
    }
}

/// Provider deadlines and retry delays, in seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSettings {
    pub connect_timeout_seconds: u64,
    pub context_discovery_timeout_seconds: u64,
    pub fallback_call_timeout_seconds: u64,
    pub retry_backoff_seconds: Vec<u64>,
}

impl Default for ProviderSettings {
    fn default() -> Self {
        Self {
            connect_timeout_seconds: 10,
            context_discovery_timeout_seconds: 10,
            fallback_call_timeout_seconds: 600,
            retry_backoff_seconds: vec![1, 2, 5, 10, 30, 60],
        }
    }
}

impl ProviderSettings {
    /// Validates the same deadlines and backoff bounds as the provider adapter.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(1..=86_400).contains(&self.connect_timeout_seconds)
            || !(1..=86_400).contains(&self.context_discovery_timeout_seconds)
            || !(1..=86_400).contains(&self.fallback_call_timeout_seconds)
        {
            return Err(invalid("provider timeout is invalid"));
        }
        let delays = &self.retry_backoff_seconds;
        if delays.is_empty()
            || delays.len() > 8
            || delays.iter().any(|seconds| !(1..=3_600).contains(seconds))
            || delays.windows(2).any(|pair| pair[0] > pair[1])
        {
            return Err(invalid("provider retry backoff is invalid"));
        }
        Ok(())
    }
}

/// Server admission ceilings and idle maintenance, in seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSettings {
    pub max_connections: usize,
    pub max_sessions: usize,
    pub session_idle_seconds: u64,
    pub session_cleanup_interval_seconds: u64,
    /// Additional configured model IDs allowed for background exploration.
    #[serde(default)]
    pub exploration_models: Vec<String>,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            max_connections: 64,
            max_sessions: 128,
            session_idle_seconds: 1_800,
            session_cleanup_interval_seconds: 60,
            exploration_models: Vec::new(),
        }
    }
}

impl ServerSettings {
    /// Validates reductions of the hard admission caps and bounded idle timing.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(1..=64).contains(&self.max_connections)
            || !(1..=128).contains(&self.max_sessions)
            || !(1..=86_400).contains(&self.session_idle_seconds)
            || !(1..=86_400).contains(&self.session_cleanup_interval_seconds)
            || self
                .exploration_models
                .iter()
                .enumerate()
                .any(|(index, id)| {
                    !crate::model::is_id_text(id) || self.exploration_models[..index].contains(id)
                })
        {
            return Err(invalid("server settings are invalid"));
        }
        Ok(())
    }
}

/// Tool network selection and filesystem ceilings. Budgets may only reduce hard caps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolsSettings {
    /// Tool subprocess networking, independent of provider access and approvals.
    #[serde(default = "network_enabled")]
    pub network_access: bool,
    /// Explicit operator-selected local permission mode.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_permission_mode"
    )]
    pub permission_mode: Option<PermissionMode>,
    pub list_entry_limit: usize,
    pub search_file_bytes: u64,
}

fn deserialize_permission_mode<'de, D>(deserializer: D) -> Result<Option<PermissionMode>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    PermissionMode::deserialize(deserializer).map(Some)
}

fn parse_permission_mode_value(value: &Value) -> Result<PermissionMode, ConfigError> {
    value
        .as_str()
        .and_then(PermissionMode::parse)
        .ok_or_else(|| invalid("permission mode is invalid"))
}

fn network_enabled() -> bool {
    true
}

/// Parse the exact value of the operator's `--network` option.
#[must_use]
pub fn parse_tool_network(value: &str) -> Option<bool> {
    match value {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }
}

impl Default for ToolsSettings {
    fn default() -> Self {
        Self {
            network_access: true,
            permission_mode: None,
            list_entry_limit: LIST_ENTRY_LIMIT,
            search_file_bytes: SEARCH_FILE_BYTES,
        }
    }
}

impl ToolsSettings {
    /// Validates reductions of the hard listing and per-file search caps.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(1..=LIST_ENTRY_LIMIT).contains(&self.list_entry_limit)
            || !(1..=SEARCH_FILE_BYTES).contains(&self.search_file_bytes)
        {
            return Err(invalid("tools settings are invalid"));
        }
        Ok(())
    }
}

/// Validated settings after built-in defaults, system base, and overlays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveSettings {
    limits: Limits,
    provider: ProviderSettings,
    server: ServerSettings,
    tools: ToolsSettings,
    launch: LaunchSettings,
    tui: TuiSettings,
    legacy_strict_tools_required: bool,
}

impl EffectiveSettings {
    /// Applies an explicit operator CLI override before constructing sessions.
    pub fn override_tool_network(&mut self, enabled: Option<bool>) {
        if let Some(enabled) = enabled {
            self.tools.network_access = enabled;
        }
    }

    /// Returns true when any layer on the selected profile's active chain
    /// sets legacy `launch.strict_tools: true`, even if a later layer sets it
    /// to false. Inactive profiles are excluded. The launch resolver combines
    /// this with CLI strict/selection precedence.
    #[must_use]
    pub fn legacy_strict_tools_required(&self) -> bool {
        self.legacy_strict_tools_required
    }

    /// Returns the explicit permission mode selected by the active layer
    /// chain, if any. Legacy `strict_tools: true` is reported separately via
    /// [`Self::legacy_strict_tools_required`].
    #[must_use]
    pub fn permission_mode(&self) -> Option<PermissionMode> {
        self.tools.permission_mode
    }

    /// Resolve once at the trusted launcher boundary. Keep the explicit
    /// selection separate so paired processes preserve legacy-only argv.
    pub fn resolve_permission_mode(
        &mut self,
        cli: Option<PermissionMode>,
        strict_flag: bool,
        real_local_tools: bool,
    ) -> Result<PermissionMode, &'static str> {
        use PermissionMode::{Development, Strict, Unrestricted};
        let configured = self.permission_mode();
        if cli.zip(configured).is_some_and(|(a, b)| a != b) {
            return Err("conflicting permission modes");
        }
        let Some(mode) = cli.or(configured) else {
            return Ok(if strict_flag || self.launch.strict_tools == Some(true) {
                Strict
            } else {
                Development
            });
        };
        if !real_local_tools {
            return Err("permission mode requires enabled local tools");
        }
        if (strict_flag || self.legacy_strict_tools_required) && mode != Strict {
            return Err("permission mode conflicts with strict tools");
        }
        if mode != Strict && !cfg!(any(target_os = "macos", target_os = "linux")) {
            return Err("permission mode unavailable on this platform");
        }
        if mode == Unrestricted && !self.tools.network_access {
            return Err("unrestricted permission mode requires enabled tool networking");
        }
        self.tools.permission_mode = Some(mode);
        Ok(mode)
    }

    /// Returns the effective run limits.
    #[must_use]
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Returns provider retry delays in seconds. The last delay is retained
    /// for subsequent retries, matching the existing adapter behavior.
    #[must_use]
    pub fn provider_retry_backoff(&self) -> &[u64] {
        &self.provider.retry_backoff_seconds
    }

    /// Returns provider deadlines and retry settings.
    #[must_use]
    pub fn provider(&self) -> &ProviderSettings {
        &self.provider
    }

    /// Returns server admission and idle maintenance settings.
    #[must_use]
    pub fn server(&self) -> &ServerSettings {
        &self.server
    }

    /// Returns tool network selection and filesystem operational ceilings.
    #[must_use]
    pub fn tools(&self) -> &ToolsSettings {
        &self.tools
    }

    /// Returns optional defaults for existing frontend startup options.
    #[must_use]
    pub fn launch(&self) -> &LaunchSettings {
        &self.launch
    }

    /// Returns frontend presentation settings.
    #[must_use]
    pub fn tui(&self) -> &TuiSettings {
        &self.tui
    }
}

/// Resolves settings with optional system base and ordered partial overlays.
/// An absent system base is normal; an explicitly named missing file is an
/// error so operators do not silently run with unexpected defaults.
pub fn load_settings(
    profile: SettingsProfile,
    base: Option<&Path>,
    overlays: &[PathBuf],
) -> Result<EffectiveSettings, ConfigError> {
    let mut values = profile.defaults();
    let env_base_set = std::env::var_os("NXA_BASE_CONFIG").is_some();
    let base_path = base.map(Path::to_path_buf).or_else(default_base_path);
    if let Some(path) = base_path {
        match std::fs::File::open(path) {
            Ok(file) => apply_layer(&mut values, &read_settings(file)?, profile)?,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && base.is_none()
                    && !env_base_set => {}
            Err(_) => return Err(invalid("base settings could not be read")),
        }
    }
    for path in overlays {
        let file =
            std::fs::File::open(path).map_err(|_| invalid("settings overlay could not be read"))?;
        let text = read_settings(file)?;
        apply_layer(&mut values, &text, profile)?;
    }
    values
        .limits
        .validate()
        .map_err(|_| invalid("runtime settings are invalid"))?;
    Ok(values)
}

fn read_settings(file: std::fs::File) -> Result<String, ConfigError> {
    read_bounded_document(
        file,
        "settings document could not be read",
        "settings document is too large",
    )
}

/// Read at most one byte beyond the budget, including for growing files and pipes.
pub(crate) fn read_bounded_document(
    file: std::fs::File,
    read_error: &'static str,
    size_error: &'static str,
) -> Result<String, ConfigError> {
    let mut text = String::new();
    file.take((MAX_DOCUMENT_BYTES + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|_| invalid(read_error))?;
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid(size_error));
    }
    Ok(text)
}

/// Returns the optional machine-wide base file path.
#[must_use]
pub fn default_base_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NXA_BASE_CONFIG") {
        return Some(PathBuf::from(path));
    }
    Some(PathBuf::from(BASE_CONFIG_PATH))
}

/// Renders a stable, secret-free representation for `--print-effective-config`.
/// The output is plain pretty JSON, without comments.
#[must_use]
pub fn settings_json(settings: &EffectiveSettings) -> String {
    settings_document(settings, None)
}

/// Add the resolved launch report without changing persisted revision-1 settings.
pub fn settings_json_with_execution(
    settings: &EffectiveSettings,
    backend: &'static str,
    mode: Option<PermissionMode>,
) -> String {
    settings_document(
        settings,
        Some(serde_json::json!({"backend":backend, "permission_mode":mode})),
    )
}

fn settings_document(settings: &EffectiveSettings, execution: Option<Value>) -> String {
    let mut document = serde_json::json!({
        "runtime": {
            "max_model_turns_per_run": settings.limits.max_model_turns_per_run,
            "max_tool_calls_per_run": settings.limits.max_tool_calls_per_run,
            "max_tool_calls_per_turn": settings.limits.max_tool_calls_per_turn,
            "run_timeout_seconds": settings.limits.run_duration.as_secs(),
            "tool_timeout_seconds": settings.limits.per_tool_timeout.as_secs(),
            "retained_context_items": settings.limits.retained_context_items,
            "max_arg_assembly_bytes": settings.limits.max_arg_assembly_bytes,
            "max_tool_output_bytes": settings.limits.max_tool_output_bytes,
            "event_data_capacity": settings.limits.event_data_capacity,
            "event_control_capacity": settings.limits.event_control_capacity,
            "max_concurrent_ops": settings.limits.max_concurrent_ops,
            "approval_expiry_seconds": settings.limits.approval_expiry.as_secs(),
        },
        "provider": settings.provider,
        "server": settings.server,
        "tools": settings.tools,
        "launch": settings.launch,
        "tui": settings.tui,
    });
    if let Some(report) = execution {
        document["execution"] = report;
    }
    serde_json::to_string_pretty(&document)
        .expect("validated operational settings are JSON serializable")
}

pub(crate) fn parse_settings(text: &str) -> Result<Value, ConfigError> {
    parse_document(&strip_comments(text)?)
}

pub(crate) fn strip_comments(text: &str) -> Result<String, ConfigError> {
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid("settings document is too large"));
    }
    let mut bytes = text.as_bytes().to_vec();
    let mut index = 0;
    let mut in_string = false;
    while index < bytes.len() {
        if in_string {
            match bytes[index] {
                b'\\' => {
                    // Leave escape validation to the strict JSON parser.
                    index += 1;
                }
                b'"' => in_string = false,
                _ => {}
            }
        } else if bytes[index] == b'"' {
            in_string = true;
        } else if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && !matches!(bytes[index], b'\n' | b'\r') {
                bytes[index] = b' ';
                index += 1;
            }
            continue;
        } else if bytes[index..].starts_with(b"/*") {
            bytes[index..index + 2].fill(b' ');
            index += 2;
            loop {
                if index >= bytes.len() {
                    return Err(invalid("settings block comment is unterminated"));
                }
                if bytes[index..].starts_with(b"*/") {
                    bytes[index..index + 2].fill(b' ');
                    index += 2;
                    break;
                }
                if !matches!(bytes[index], b'\n' | b'\r') {
                    bytes[index] = b' ';
                }
                index += 1;
            }
            continue;
        }
        index += 1;
    }
    // Entire comments become ASCII spaces; all other UTF-8 bytes stay intact.
    String::from_utf8(bytes).map_err(|_| invalid("settings document is invalid"))
}

fn apply_layer(
    settings: &mut EffectiveSettings,
    text: &str,
    profile: SettingsProfile,
) -> Result<(), ConfigError> {
    let root = parse_settings(text)?;
    let object = root
        .as_object()
        .ok_or(invalid("settings document is invalid"))?;
    reject_unknown(object, &["revision", "defaults", "profiles", "tui"])?;
    if object.get("revision").and_then(Value::as_u64) != Some(SETTINGS_REVISION) {
        return Err(invalid("settings revision is unsupported"));
    }
    if let Some(defaults) = object.get("defaults") {
        apply_profile(settings, section(defaults)?, true)?;
    }
    if let Some(tui) = object.get("tui") {
        apply_tui(settings, tui)?;
    }
    if let Some(profiles) = object.get("profiles") {
        let profiles = profiles
            .as_object()
            .ok_or(invalid("settings profiles are invalid"))?;
        if profiles
            .keys()
            .any(|key| !["tui", "server"].contains(&key.as_str()))
        {
            return Err(invalid("settings profile name is invalid"));
        }
        let inherited = settings.clone();
        for (key, value) in profiles {
            if key == profile.key() {
                apply_profile(settings, section(value)?, true)?;
            } else {
                // Invalid inactive profiles must not become latent startup
                // failures, and unused profiles never select or conflict with
                // the active permission mode chain.
                apply_profile(&mut inherited.clone(), section(value)?, false)?;
            }
        }
    }
    Ok(())
}

fn section(value: &Value) -> Result<&Map<String, Value>, ConfigError> {
    value
        .as_object()
        .ok_or(invalid("settings section is invalid"))
}

fn apply_profile(
    settings: &mut EffectiveSettings,
    object: &Map<String, Value>,
    active: bool,
) -> Result<(), ConfigError> {
    reject_unknown(
        object,
        &["runtime", "provider", "server", "tools", "launch", "tui"],
    )?;
    if let Some(runtime) = object.get("runtime") {
        let runtime = section(runtime)?;
        reject_unknown(
            runtime,
            &[
                "max_model_turns_per_run",
                "max_tool_calls_per_run",
                "max_tool_calls_per_turn",
                "run_timeout_seconds",
                "tool_timeout_seconds",
                "retained_context_items",
                "max_arg_assembly_bytes",
                "max_tool_output_bytes",
                "event_data_capacity",
                "event_control_capacity",
                "max_concurrent_ops",
                "approval_expiry_seconds",
            ],
        )?;
        set_u32(
            runtime,
            "max_model_turns_per_run",
            &mut settings.limits.max_model_turns_per_run,
        )?;
        set_u32(
            runtime,
            "max_tool_calls_per_run",
            &mut settings.limits.max_tool_calls_per_run,
        )?;
        set_u32(
            runtime,
            "max_tool_calls_per_turn",
            &mut settings.limits.max_tool_calls_per_turn,
        )?;
        set_duration(
            runtime,
            "run_timeout_seconds",
            &mut settings.limits.run_duration,
        )?;
        set_duration(
            runtime,
            "tool_timeout_seconds",
            &mut settings.limits.per_tool_timeout,
        )?;
        set_usize(
            runtime,
            "retained_context_items",
            &mut settings.limits.retained_context_items,
        )?;
        set_usize(
            runtime,
            "max_arg_assembly_bytes",
            &mut settings.limits.max_arg_assembly_bytes,
        )?;
        set_usize(
            runtime,
            "max_tool_output_bytes",
            &mut settings.limits.max_tool_output_bytes,
        )?;
        set_usize(
            runtime,
            "event_data_capacity",
            &mut settings.limits.event_data_capacity,
        )?;
        set_usize(
            runtime,
            "event_control_capacity",
            &mut settings.limits.event_control_capacity,
        )?;
        set_usize(
            runtime,
            "max_concurrent_ops",
            &mut settings.limits.max_concurrent_ops,
        )?;
        set_duration(
            runtime,
            "approval_expiry_seconds",
            &mut settings.limits.approval_expiry,
        )?;
    }
    if let Some(provider) = object.get("provider") {
        let provider = section(provider)?;
        reject_unknown(
            provider,
            &[
                "connect_timeout_seconds",
                "context_discovery_timeout_seconds",
                "fallback_call_timeout_seconds",
                "retry_backoff_seconds",
            ],
        )?;
        set_seconds(
            provider,
            "connect_timeout_seconds",
            &mut settings.provider.connect_timeout_seconds,
        )?;
        set_seconds(
            provider,
            "context_discovery_timeout_seconds",
            &mut settings.provider.context_discovery_timeout_seconds,
        )?;
        set_seconds(
            provider,
            "fallback_call_timeout_seconds",
            &mut settings.provider.fallback_call_timeout_seconds,
        )?;
        if let Some(delays) = provider.get("retry_backoff_seconds") {
            let delays = delays
                .as_array()
                .ok_or(invalid("provider retry backoff is invalid"))?;
            let mut parsed = Vec::with_capacity(delays.len());
            for value in delays {
                let seconds = value
                    .as_u64()
                    .ok_or(invalid("provider retry backoff is invalid"))?;
                parsed.push(seconds);
            }
            settings.provider.retry_backoff_seconds = parsed;
        }
        settings.provider.validate()?;
    }
    if let Some(server) = object.get("server") {
        let mut merged = serde_json::to_value(&settings.server)
            .map_err(|_| invalid("server settings are invalid"))?;
        merge_partial(&mut merged, server)?;
        let server: ServerSettings =
            serde_json::from_value(merged).map_err(|_| invalid("server settings are invalid"))?;
        server.validate()?;
        settings.server = server;
    }
    if let Some(tools) = object.get("tools") {
        let tools = section(tools)?;
        let mut overlay = tools.clone();
        let explicit_mode = overlay
            .remove("permission_mode")
            .map(|value| parse_permission_mode_value(&value))
            .transpose()?;
        let previous_mode = settings.tools.permission_mode;
        if active
            && let Some(mode) = explicit_mode
            && let Some(previous) = previous_mode
            && previous != mode
        {
            return Err(invalid("conflicting permission modes"));
        }
        let mut merged = serde_json::to_value(&settings.tools)
            .map_err(|_| invalid("tools settings are invalid"))?;
        merge_partial(&mut merged, &Value::Object(overlay))?;
        let mut parsed: ToolsSettings =
            serde_json::from_value(merged).map_err(|_| invalid("tools settings are invalid"))?;
        parsed.validate()?;
        parsed.permission_mode = explicit_mode.or(previous_mode);
        settings.tools = parsed;
    }
    if let Some(launch) = object.get("launch") {
        section(launch)?;
        if launch
            .as_object()
            .and_then(|launch| launch.get("server_tools"))
            .and_then(Value::as_str)
            .is_some_and(|mode| matches!(mode, "fake" | "fakes"))
        {
            return Err(invalid("server_tools fake was removed; use none"));
        }
        let overlay: LaunchSettings = serde_json::from_value(launch.clone())
            .map_err(|_| invalid("startup settings are invalid"))?;
        let mut merged = settings.launch.clone();
        if overlay.execution.is_some() {
            merged.execution = overlay.execution;
        }
        if overlay.strict_tools.is_some() {
            if active && overlay.strict_tools == Some(true) {
                settings.legacy_strict_tools_required = true;
            }
            merged.strict_tools = overlay.strict_tools;
        }
        if overlay.tools_root.is_some() {
            merged.tools_root = overlay.tools_root;
        }
        if overlay.server_port.is_some() {
            merged.server_port = overlay.server_port;
        }
        if overlay.server_tools.is_some() {
            merged.server_tools = overlay.server_tools;
        }
        if overlay.session_store.is_some() {
            merged.session_store = overlay.session_store;
        }
        if overlay.auth_token_env.is_some() {
            merged.auth_token_env = overlay.auth_token_env;
        }
        merged.validate()?;
        settings.launch = merged;
    }
    if let Some(tui) = object.get("tui") {
        apply_tui(settings, tui)?;
    }
    if active
        && settings.legacy_strict_tools_required
        && settings
            .tools
            .permission_mode
            .is_some_and(|mode| mode != PermissionMode::Strict)
    {
        return Err(invalid(
            "conflicting permission mode and legacy strict tools",
        ));
    }
    settings
        .limits
        .validate()
        .map_err(|_| invalid("runtime settings are invalid"))?;
    Ok(())
}

fn apply_tui(settings: &mut EffectiveSettings, overlay: &Value) -> Result<(), ConfigError> {
    let mut merged =
        serde_json::to_value(&settings.tui).map_err(|_| invalid("TUI settings are invalid"))?;
    merge_partial(&mut merged, overlay)?;
    let tui: TuiSettings =
        serde_json::from_value(merged).map_err(|_| invalid("TUI settings are invalid"))?;
    tui.validate()?;
    settings.tui = tui;
    Ok(())
}

fn merge_partial(target: &mut Value, overlay: &Value) -> Result<(), ConfigError> {
    if let Value::Object(current) = target {
        let overlay = section(overlay)?;
        for (key, value) in overlay {
            let target = current
                .get_mut(key)
                .ok_or(invalid("settings document contains an unknown field"))?;
            merge_partial(target, value)?;
        }
    } else {
        *target = overlay.clone();
    }
    Ok(())
}

fn set_seconds(
    object: &Map<String, Value>,
    key: &str,
    target: &mut u64,
) -> Result<(), ConfigError> {
    if let Some(value) = object.get(key) {
        *target = value
            .as_u64()
            .filter(|value| *value > 0 && *value <= 86_400)
            .ok_or(invalid("provider timeout is invalid"))?;
    }
    Ok(())
}

fn set_u32(object: &Map<String, Value>, key: &str, target: &mut u32) -> Result<(), ConfigError> {
    if let Some(value) = object.get(key) {
        *target = value
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0 && *value <= 1_000_000)
            .ok_or(invalid("runtime settings are invalid"))?;
    }
    Ok(())
}

fn set_usize(
    object: &Map<String, Value>,
    key: &str,
    target: &mut usize,
) -> Result<(), ConfigError> {
    if let Some(value) = object.get(key) {
        *target = value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value > 0 && *value <= 1_073_741_824)
            .ok_or(invalid("runtime settings are invalid"))?;
    }
    Ok(())
}

fn set_duration(
    object: &Map<String, Value>,
    key: &str,
    target: &mut Duration,
) -> Result<(), ConfigError> {
    if let Some(value) = object.get(key) {
        let seconds = value
            .as_u64()
            .filter(|value| *value > 0 && *value <= 86_400)
            .ok_or(invalid("runtime settings are invalid"))?;
        *target = Duration::from_secs(seconds);
    }
    Ok(())
}

fn reject_unknown(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), ConfigError> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid("settings document contains an unknown field"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
