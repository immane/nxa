//! OpenAI-compatible chat completions adapter over blocking std sockets,
//! with streaming SSE parsing and platform-specific verified TLS.

mod error;
use error::*;
mod retry;
use retry::*;
mod discovery;
use discovery::*;
mod streaming;
use streaming::*;
mod sse;
use sse::*;
mod http;
use http::*;
mod request;
use request::*;

use std::collections::{BTreeMap, HashMap};
use std::io::{IsTerminal, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
use std::process::{Child, Stdio};
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use nxa_config::settings::ProviderSettings;
use nxa_config::{CredentialRef, ProtocolKind, ProviderProfile};
use nxa_core::{
    AgentError, CallCandidate, CorrelationData, ErrorCategory, FinishReason, Limits,
    ModelContextItem, ModelRequest, ProviderCapabilities, ProviderContext, ProviderEvent,
    ProviderPort, RetryGuidance, TurnFinished, Usage, UsageFinality,
};
use serde_json::{Value, json};

#[cfg(unix)]
mod bridge_transport;
#[cfg(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
mod native_tls_transport;
#[cfg(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
use native_tls_transport::spawn_tls;

/// Maximum aggregated response content in bytes per turn, covering answer
/// text, reasoning traces, and tool-call arguments together.
pub const MAX_RESPONSE_BYTES: usize = 8_388_608;
/// SSE framing and JSON envelopes can be substantially larger than the
/// response content. Bound total bytes read separately from retained content.
const MAX_STREAM_WIRE_BYTES: usize = 64 * 1_024 * 1_024;
/// Bound one not-yet-parsed SSE record so a peer cannot stream an endless line.
const MAX_SSE_RECORD_BYTES: usize = MAX_RESPONSE_BYTES;
/// Maximum vendor model name in bytes, matching the configuration bound.
pub const MAX_MODEL_LEN: usize = 128;
const MAX_CONTEXT_METADATA_BYTES: usize = 256 * 1024;
const MAX_CATALOG_BYTES: usize = 12 * 1024 * 1024;
/// Maximum response head (status line plus headers) in bytes. Anything
/// larger fails instead of accumulating unboundedly while the head is still
/// incomplete.
const MAX_HEAD_BYTES: usize = 16_384;
/// Read poll quantum: cancellation and deadlines are re-checked between
/// quanta so a stalled peer cannot park the worker past its bound.
const READ_QUANTUM: Duration = Duration::from_secs(1);
/// The TLS stdout pump retains at most this many fixed-size chunks while the
/// parser is behind (128 KiB total). A closed consumer releases a blocked send.
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
const TLS_PUMP_CHUNKS: usize = 16;
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
const TLS_PUMP_CHUNK_BYTES: usize = 8_192;
/// Bound distinct provider tool identities before creating accumulator state.
const MAX_SSE_TOOL_IDENTITIES: usize = Limits::M0_TEST_TOOL_CALLS_PER_TURN as usize;
/// Bound record count independently of byte limits to cap parser CPU work.
/// Leave room for several framing events per output token at the request cap.
const MAX_SSE_RECORDS: usize = 262_144;

/// Configured HTTP protocol provider with verified HTTPS support.
/// The profile selects Chat Completions,
/// Responses, or Anthropic Messages; see [`OpenAiProvider::from_profile`].
#[derive(Clone)]
pub struct OpenAiProvider {
    operational_settings: ProviderSettings,
    context_management: nxa_core::ContextManagementSettings,
    task_reasoning_effort: Option<nxa_core::ReasoningEffort>,
    host: String,
    port: u16,
    base_path: String,
    credential: Option<CredentialRef>,
    credential_value: Option<String>,
    discovered_window: Option<std::sync::Arc<Mutex<Option<nxa_core::ContextWindow>>>>,
    model: String,
    use_tls: bool,
    webvm_bridge_socket: Option<std::path::PathBuf>,
    protocol: ProtocolKind,
    /// Optional separate adapter/model for summarization requests.
    summary_provider: Option<Box<OpenAiProvider>>,
    /// Optional configured summary output token cap.
    summary_max_output_tokens: Option<u32>,
}

/// One automatic metadata lookup. Only a definitive metadata answer may be
/// shared through the process-wide cache: credential and transport failures
/// must remain retryable for other sessions using the same model.
#[derive(Clone, Copy)]
struct ContextDiscovery {
    window: Option<u32>,
    cacheable: bool,
}

impl ContextDiscovery {
    const fn found(window: u32) -> Self {
        Self {
            window: Some(window),
            cacheable: true,
        }
    }

    const fn absent() -> Self {
        Self {
            window: None,
            cacheable: true,
        }
    }

    const fn unknown() -> Self {
        Self {
            window: None,
            cacheable: false,
        }
    }
}

impl OpenAiProvider {
    /// Builds an adapter for one `http` or `https` base URL (for example
    /// `http://localhost:11434/v1` or `https://api.example.com/v1`),
    /// credential reference, and vendor model name.
    ///
    /// Plain `http` goes over direct TCP. `https` uses verified TLS.
    /// Other schemes are refused here, before any secret resolves.
    pub fn new(
        endpoint: &str,
        credential: CredentialRef,
        model: impl Into<String>,
    ) -> Result<Self, AgentError> {
        Self::new_for_protocol(endpoint, credential, model, ProtocolKind::ChatCompletions)
    }

    /// Builds a provider for a configured wire protocol.
    pub fn new_for_protocol(
        endpoint: &str,
        credential: CredentialRef,
        model: impl Into<String>,
        protocol: ProtocolKind,
    ) -> Result<Self, AgentError> {
        Self::build(endpoint, Some(credential), model.into(), protocol)
    }

    fn build(
        endpoint: &str,
        credential: Option<CredentialRef>,
        model: String,
        protocol: ProtocolKind,
    ) -> Result<Self, AgentError> {
        if model.is_empty() || model.len() > MAX_MODEL_LEN {
            return Err(provider_error_inner(
                ErrorCategory::InvalidInput,
                "provider model is invalid",
            ));
        }
        let (use_tls, rest) = if let Some(rest) = endpoint.strip_prefix("http://") {
            (false, rest)
        } else if let Some(rest) = endpoint.strip_prefix("https://") {
            (true, rest)
        } else {
            return Err(provider_error_inner(
                ErrorCategory::UnsupportedCapability,
                "provider endpoint scheme is unsupported",
            ));
        };
        let (authority, base_path) = match rest.split_once('/') {
            Some((authority, path)) => (authority, format!("/{path}")),
            None => (rest, String::new()),
        };
        if authority.is_empty()
            || authority
                .chars()
                .any(|c| c.is_ascii_control() || c == ' ' || c == '@')
        {
            return Err(provider_error_inner(
                ErrorCategory::InvalidInput,
                "provider endpoint is invalid",
            ));
        }
        if base_path.chars().any(|c| c.is_ascii_control() || c == ' ') {
            return Err(provider_error_inner(
                ErrorCategory::InvalidInput,
                "provider endpoint is invalid",
            ));
        }
        let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
            let Some(end) = bracketed.find(']') else {
                return Err(provider_error_inner(
                    ErrorCategory::InvalidInput,
                    "provider endpoint is invalid",
                ));
            };
            let inner = &bracketed[..end];
            let remainder = &bracketed[end + 1..];
            if inner.is_empty()
                || inner
                    .chars()
                    .any(|c| c.is_ascii_control() || c == ' ' || c == '@' || c == '[' || c == ']')
            {
                return Err(provider_error_inner(
                    ErrorCategory::InvalidInput,
                    "provider endpoint is invalid",
                ));
            }
            let port = if remainder.is_empty() {
                if use_tls { 443 } else { 80 }
            } else if let Some(port_text) = remainder.strip_prefix(':') {
                port_text.parse().map_err(|_| {
                    provider_error_inner(
                        ErrorCategory::InvalidInput,
                        "provider endpoint is invalid",
                    )
                })?
            } else {
                return Err(provider_error_inner(
                    ErrorCategory::InvalidInput,
                    "provider endpoint is invalid",
                ));
            };
            (inner.to_owned(), port)
        } else {
            if authority.chars().any(|c| c == '[' || c == ']') {
                return Err(provider_error_inner(
                    ErrorCategory::InvalidInput,
                    "provider endpoint is invalid",
                ));
            }
            match authority.split_once(':') {
                Some((host, port)) => (
                    host.to_owned(),
                    port.parse().map_err(|_| {
                        provider_error_inner(
                            ErrorCategory::InvalidInput,
                            "provider endpoint is invalid",
                        )
                    })?,
                ),
                None => (authority.to_owned(), if use_tls { 443 } else { 80 }),
            }
        };
        if host.is_empty()
            || host
                .chars()
                .any(|c| c.is_ascii_control() || c == ' ' || c == '@')
        {
            return Err(provider_error_inner(
                ErrorCategory::InvalidInput,
                "provider endpoint is invalid",
            ));
        }
        Ok(Self {
            operational_settings: ProviderSettings::default(),
            context_management: nxa_core::ContextManagementSettings::default(),
            task_reasoning_effort: None,
            host,
            port,
            base_path: base_path.trim_end_matches('/').to_owned(),
            credential,
            credential_value: None,
            discovered_window: None,
            model,
            use_tls,
            webvm_bridge_socket: None,
            protocol,
            summary_provider: None,
            summary_max_output_tokens: None,
        })
    }

    /// Builds an adapter from a configured provider profile plus the vendor
    /// model string to send (a selected [`ModelEntry`] name or the profile
    /// default). The protocol determines endpoint, authentication headers,
    /// request/response mapping, and stream termination rules; direct/relay
    /// remains an independent routing selection.
    ///
    /// [`ModelEntry`]: nxa_config::ModelEntry
    pub fn from_profile(profile: &ProviderProfile, model: &str) -> Result<Self, AgentError> {
        let endpoint = profile.endpoint.as_deref().ok_or_else(|| {
            provider_error_inner(ErrorCategory::InvalidInput, "provider endpoint is missing")
        })?;
        let mut adapter = Self::new_for_protocol(
            endpoint,
            profile.credential.clone(),
            model,
            profile.protocol,
        )?;
        if profile.task_reasoning_effort.is_some()
            && (profile.adapter != nxa_config::AdapterKind::Direct
                || !(adapter.is_ollama_endpoint() || adapter.is_deepseek_endpoint()))
        {
            return Err(provider_error_inner(
                ErrorCategory::UnsupportedCapability,
                "task reasoning effort requires an Ollama or official DeepSeek Chat Completions endpoint",
            ));
        }
        adapter.task_reasoning_effort = profile.task_reasoning_effort;
        Ok(adapter)
    }

    /// Whether this endpoint can receive a saved key without sending it over
    /// cleartext on the network. Local HTTP requires a literal loopback IP.
    #[must_use]
    pub fn allows_saved_key(&self) -> bool {
        self.use_tls
            || self
                .host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    /// Validates a resolved exploration model without credentials or network
    /// discovery. The caller installs the resolved credential after admission.
    pub fn for_exploration(
        selection: &nxa_config::ExplorationModel,
        settings: &ProviderSettings,
    ) -> Result<Self, AgentError> {
        let adapter = Self::from_profile(&selection.provider, &selection.vendor_model)?
            .with_operational_settings(settings)?
            .with_context_management(selection.context_management);
        let capabilities = adapter.capabilities();
        if !capabilities.text || !capabilities.tool_calls {
            return Err(provider_error_inner(
                ErrorCategory::UnsupportedCapability,
                "exploration requires text and tool calls",
            ));
        }
        Ok(adapter)
    }

    /// Binds timeout and retry settings without performing any network I/O.
    /// Apply this before context discovery so its timeout also takes effect.
    ///
    /// # Errors
    /// Rejects zero, excessive, empty, or decreasing operational bounds.
    pub fn with_operational_settings(
        mut self,
        settings: &ProviderSettings,
    ) -> Result<Self, AgentError> {
        Self::validate_operational_settings(settings)?;
        self.operational_settings = settings.clone();
        Ok(self)
    }

    /// Checks public operational settings defensively before installing them.
    pub fn validate_operational_settings(settings: &ProviderSettings) -> Result<(), AgentError> {
        if !(1..=86_400).contains(&settings.connect_timeout_seconds)
            || !(1..=86_400).contains(&settings.context_discovery_timeout_seconds)
            || !(1..=86_400).contains(&settings.fallback_call_timeout_seconds)
            || settings.retry_backoff_seconds.is_empty()
            || settings.retry_backoff_seconds.len() > 8
            || settings
                .retry_backoff_seconds
                .iter()
                .any(|seconds| !(1..=3_600).contains(seconds))
            || settings
                .retry_backoff_seconds
                .windows(2)
                .any(|pair| pair[0] > pair[1])
        {
            return Err(provider_error_inner(
                ErrorCategory::InvalidInput,
                "provider operational settings are invalid",
            ));
        }
        Ok(())
    }

    /// Supplies an already-resolved credential value. The server resolves the
    /// stored-credential file at the configured location before the adapter is
    /// created, avoiding a second lookup at the default path.
    #[must_use]
    pub fn with_resolved_credential(mut self, value: impl Into<String>) -> Self {
        self.credential_value = Some(value.into());
        self
    }

    /// Routes HTTPS provider traffic through the WebVM Provider Bridge Unix
    /// socket. This is opt-in; native nxa keeps its normal TLS transport.
    #[must_use]
    pub fn with_webvm_bridge_socket(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.webvm_bridge_socket = Some(path.into());
        self
    }

    #[cfg(unix)]
    fn bridge_socket_path(&self) -> Option<std::path::PathBuf> {
        self.webvm_bridge_socket.clone().or_else(|| {
            std::env::var_os("NXA_WEBVM_PROVIDER_SOCKET")
                .filter(|value| !value.is_empty())
                .map(std::path::PathBuf::from)
        })
    }

    fn resolved_credential(&self) -> Option<String> {
        let reference = self.credential.as_ref()?;
        self.credential_value
            .clone()
            .or_else(|| nxa_config::resolve_credential(reference).ok())
    }

    /// Binds validated host settings. This does not perform discovery or enable
    /// token counting or automatic compaction for any protocol.
    #[must_use]
    pub fn with_context_management(
        mut self,
        settings: nxa_core::ContextManagementSettings,
    ) -> Self {
        self.context_management = settings;
        self
    }

    /// Routes summary requests to a separately resolved adapter/model. The
    /// primary adapter remains the fallback when this setting is rejected or
    /// unavailable at configuration resolution time.
    #[must_use]
    pub fn with_summary_adapter(
        mut self,
        summary: Box<OpenAiProvider>,
        max_output_tokens: Option<u32>,
    ) -> Self {
        self.summary_provider = Some(summary);
        self.summary_max_output_tokens = max_output_tokens;
        self
    }

    /// Sets only a summary output token cap while keeping the session model.
    #[must_use]
    pub fn with_summary_max_output_tokens(mut self, max_output_tokens: Option<u32>) -> Self {
        self.summary_max_output_tokens = max_output_tokens;
        self
    }

    /// Configured summary model name when a separate summary adapter is active.
    #[must_use]
    pub fn summary_model(&self) -> Option<&str> {
        self.summary_provider
            .as_ref()
            .map(|provider| provider.model.as_str())
    }

    /// Best-effort model metadata discovery. Explicit configuration wins;
    /// malformed metadata and transient failures leave the window unknown.
    /// Frontends should use `supports_context_discovery` before calling this.
    #[must_use]
    pub fn discover_context_management(self) -> Self {
        if self.context_management.window.is_some()
            || self.protocol != ProtocolKind::ChatCompletions
        {
            return self;
        }
        let key = self.context_discovery_cache_key();
        let now = Instant::now();
        if let Some(key) = key.as_deref()
            && let Some(window) = cached_context_window(key, now)
        {
            diagnostic(format_args!(
                "nxa-openai: context discovery source={} outcome=cached window_tokens={window:?}",
                self.context_discovery_source(),
            ));
            return self.apply_discovered_context(window);
        }
        let discovery = if self.is_opencode_go_endpoint() {
            self.discover_opencode_go_context_window()
        } else {
            self.discover_ollama_context_window()
        };
        if let Some(key) = key.as_deref()
            && discovery.cacheable
        {
            store_context_window(key, discovery.window, now);
        }
        self.apply_discovered_context(discovery.window)
    }

    /// Process-wide discovery reuse key. Model metadata is a property of the
    /// model (and, for local Ollama, of the selected endpoint), not of one
    /// session, so a fresh server session must not refetch it.
    fn context_discovery_cache_key(&self) -> Option<String> {
        if self.is_opencode_go_endpoint() {
            Some(format!("opencode-go|{}", self.model))
        } else if self.is_ollama_endpoint() {
            Some(format!(
                "ollama|{}|{}|{}|{}|{}",
                self.use_tls, self.host, self.port, self.base_path, self.model
            ))
        } else {
            None
        }
    }

    fn context_discovery_source(&self) -> &'static str {
        if self.is_opencode_go_endpoint() {
            "models.dev/opencode-go"
        } else {
            "ollama"
        }
    }

    fn apply_discovered_context(mut self, tokens: Option<u32>) -> Self {
        if let Some(tokens) = tokens
            && let Ok(window) =
                nxa_core::ContextWindow::new(tokens, nxa_core::ContextWindowSource::ModelMetadata)
        {
            self.context_management.window = Some(window);
        }
        self
    }

    /// Conservative frontend hint for when to invoke automatic Ollama
    /// discovery without probing unrelated Chat Completions APIs.
    #[must_use]
    pub fn is_ollama_endpoint(&self) -> bool {
        self.protocol == ProtocolKind::ChatCompletions
            && (self.port == 11_434 || self.host.to_ascii_lowercase().contains("ollama"))
    }

    fn is_deepseek_endpoint(&self) -> bool {
        self.protocol == ProtocolKind::ChatCompletions
            && self.use_tls
            && self.port == 443
            && self.host.eq_ignore_ascii_case("api.deepseek.com")
    }

    /// Whether this is the official OpenCode Go Chat Completions endpoint.
    #[must_use]
    pub fn is_opencode_go_endpoint(&self) -> bool {
        self.protocol == ProtocolKind::ChatCompletions
            && self.use_tls
            && self.host.eq_ignore_ascii_case("opencode.ai")
            && self.port == 443
            && self.base_path == "/inference/go/openai/v1"
    }

    // Go's catalog lists low/high/max, not a thinking toggle. Do not
    // infer support from a DeepSeek model name on arbitrary gateways.
    fn supports_go_low_effort(&self) -> bool {
        self.is_opencode_go_endpoint() && self.model == "deepseek-v4.1-flash"
    }

    /// Whether the frontend should attempt automatic metadata discovery.
    #[must_use]
    pub fn supports_context_discovery(&self) -> bool {
        self.is_ollama_endpoint() || self.is_opencode_go_endpoint()
    }

    /// Opts in to discovery at run admission, off the runtime executor.
    pub fn with_deferred_context_discovery(mut self) -> Self {
        if self.supports_context_discovery() {
            self.discovered_window = Some(Default::default());
        }
        self
    }

    /// Shares the session's discovery result only for the same wire selection.
    pub fn reuse_context_discovery(&mut self, previous: &Self) {
        if self.host == previous.host
            && self.port == previous.port
            && self.use_tls == previous.use_tls
            && self.base_path == previous.base_path
            && self.protocol == previous.protocol
            && self.model == previous.model
            && self.credential == previous.credential
            && self.credential_value == previous.credential_value
        {
            self.discovered_window = previous.discovered_window.clone();
        }
    }

    /// An anonymous adapter is pinned to one origin and cannot resolve a key.
    pub fn free(id: &str) -> Result<Self, AgentError> {
        let (preset, model) = nxa_config::presets::free_model(id).ok_or_else(|| {
            provider_error_inner(ErrorCategory::InvalidInput, "unknown Free model")
        })?;
        Self::build(preset.endpoint, None, model.to_owned(), preset.protocol)
    }

    pub(crate) fn free_catalog() -> Result<Vec<String>, AgentError> {
        let mut models = Vec::new();
        for preset in nxa_config::presets::FREE_SOURCES {
            let adapter = Self::build(preset.endpoint, None, "catalog".into(), preset.protocol)?;
            // One unavailable directory must not disable the other source.
            let Ok(available) = adapter.list_models("") else {
                continue;
            };
            models.extend(
                preset
                    .recommended
                    .iter()
                    .filter(|name| available.iter().any(|id| id == **name))
                    .map(|name| format!("free/{}/{name}", preset.name)),
            );
        }
        if models.is_empty() {
            return Err(provider_error_inner(
                ErrorCategory::Protocol,
                "Free unavailable. Retry later or connect a provider.",
            ));
        }
        Ok(models)
    }

    /// Lists vendor model IDs without starting inference or following redirects.
    /// The host must first choose a preset or an explicitly configured origin.
    pub fn list_models(&self, token: &str) -> Result<Vec<String>, AgentError> {
        let go = self.is_opencode_go_endpoint();
        let ollama = self.is_ollama_endpoint();
        if (!self.allows_saved_key() && !(ollama && self.host.eq_ignore_ascii_case("localhost")))
            || self.base_path.contains(['?', '#'])
        {
            return Err(provider_error_inner(
                ErrorCategory::UnsupportedCapability,
                "model discovery needs HTTPS or local Ollama/loopback HTTP",
            ));
        }
        if (!ollama && self.credential.is_some() && token.is_empty())
            || (self.credential.is_none() && !token.is_empty())
            || token.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(provider_error_inner(
                ErrorCategory::Authentication,
                "provide a valid API key to load models",
            ));
        }
        let auth = if token.is_empty() || !self.allows_saved_key() {
            String::new()
        } else if self.protocol == ProtocolKind::AnthropicMessages {
            format!("x-api-key: {token}\r\nanthropic-version: 2023-06-01\r\n")
        } else {
            format!("authorization: Bearer {token}\r\n")
        };
        let malformed = || {
            provider_error_inner(
                ErrorCategory::Protocol,
                "provider model directory is invalid",
            )
        };
        let path = if go {
            // The catalog is public. Verify access separately without inference.
            self.catalog_get("/inference/go/v1/usage", &auth, 32 * 1024)?;
            "/inference/go/v1/models".to_owned()
        } else if ollama {
            format!(
                "{}/api/tags",
                self.base_path
                    .strip_suffix("/v1")
                    .unwrap_or(&self.base_path)
            )
        } else if self.protocol == ProtocolKind::AnthropicMessages {
            let prefix = self
                .base_path
                .strip_suffix("/v1")
                .unwrap_or(&self.base_path);
            format!("{prefix}/v1/models?limit=100")
        } else {
            format!("{}/models", self.base_path)
        };
        let response = self.catalog_get(&path, if go { "" } else { &auth }, 2 * 1024 * 1024)?;
        let value: Value = serde_json::from_slice(&response).map_err(|_| malformed())?;
        let entries = value[if ollama { "models" } else { "data" }]
            .as_array()
            .ok_or_else(malformed)?;
        let mut models: Vec<_> = entries
            .iter()
            .filter(|entry| !go || entry["type"].as_str().is_none_or(|kind| kind == "chat"))
            .filter_map(|entry| entry[if ollama { "name" } else { "id" }].as_str())
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= MAX_MODEL_LEN
                    && id.trim() == *id
                    && !id.bytes().any(|byte| byte.is_ascii_control())
                    && (token.is_empty()
                        || (*id != token && (token.len() < 8 || !id.contains(token))))
            })
            .map(str::to_owned)
            .collect();
        models.sort_unstable();
        models.dedup();
        Ok(models)
    }

    fn catalog_get(&self, path: &str, auth: &str, max_bytes: usize) -> Result<Vec<u8>, AgentError> {
        let address = join_host_port(&self.host, self.port);
        let request = format!(
            "GET {path} HTTP/1.1\r\nhost: {address}\r\nuser-agent: nxa/{}\r\naccept: application/json\r\n{auth}connection: close\r\n\r\n",
            env!("CARGO_PKG_VERSION")
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let (category, message) =
            match read_metadata_response(self, request.as_bytes(), max_bytes, deadline) {
                Some((200..=299, body)) => return Ok(body),
                Some((401, _)) => (
                    ErrorCategory::Authentication,
                    "the provider rejected the API key",
                ),
                Some((403, _)) => (
                    ErrorCategory::Authentication,
                    "this key or account is not allowed to access the provider",
                ),
                Some((404 | 405 | 501, _)) => (
                    ErrorCategory::UnsupportedCapability,
                    "this endpoint does not offer a model directory",
                ),
                Some((429, _)) => (
                    ErrorCategory::RateLimited,
                    "model directory is rate limited; try again later",
                ),
                None if Instant::now() >= deadline => {
                    (ErrorCategory::Timeout, "model directory request timed out")
                }
                _ => (
                    ErrorCategory::Protocol,
                    "could not load the provider model directory",
                ),
            };
        Err(provider_error_inner(category, message))
    }

    fn discover_opencode_go_context_window(&self) -> ContextDiscovery {
        let Ok(catalog) = Self::build(
            nxa_config::presets::METADATA_CATALOG_ENDPOINT,
            self.credential.clone(),
            self.model.clone(),
            ProtocolKind::ChatCompletions,
        )
        .and_then(|catalog| catalog.with_operational_settings(&self.operational_settings)) else {
            return ContextDiscovery::unknown();
        };
        self.discover_opencode_go_from(&catalog)
    }

    fn discover_opencode_go_from(&self, catalog: &Self) -> ContextDiscovery {
        let started = Instant::now();
        let address = join_host_port(&catalog.host, catalog.port);
        let request = format!(
            "GET /api.json HTTP/1.1\r\nhost: {address}\r\nuser-agent: nxa/{}\r\naccept: application/json\r\nconnection: close\r\n\r\n",
            env!("CARGO_PKG_VERSION")
        );
        let response =
            read_context_metadata_response(catalog, request.as_bytes(), MAX_CATALOG_BYTES);
        let metadata = response
            .as_deref()
            .and_then(|response| parse_opencode_go_context_window(response, &self.model));
        let (discovery, outcome) = match (&response, metadata) {
            (None, _) => (ContextDiscovery::unknown(), "request_failed"),
            (Some(_), None) => (ContextDiscovery::unknown(), "model_metadata_invalid"),
            (Some(_), Some(None)) => (ContextDiscovery::absent(), "model_metadata_missing"),
            (Some(_), Some(Some(window))) => (ContextDiscovery::found(window), "discovered"),
        };
        let window = discovery.window;
        // Log only bounded metadata: never credentials, response bodies or URLs.
        diagnostic(format_args!(
            "nxa-openai: context discovery source=models.dev/opencode-go outcome={outcome} elapsed_ms={} timeout_seconds={} window_tokens={window:?}",
            started.elapsed().as_millis(),
            catalog
                .operational_settings
                .context_discovery_timeout_seconds,
        ));
        discovery
    }

    fn discover_ollama_context_window(&self) -> ContextDiscovery {
        let Some(token) = self.resolved_credential() else {
            return ContextDiscovery::unknown();
        };
        if token.bytes().any(|byte| byte.is_ascii_control()) {
            return ContextDiscovery::unknown();
        }
        let api_prefix = self
            .base_path
            .strip_suffix("/v1")
            .unwrap_or(&self.base_path);
        let path = format!("{api_prefix}/api/show");
        let Ok(body) = serde_json::to_vec(&json!({ "model": self.model })) else {
            return ContextDiscovery::unknown();
        };
        let address = join_host_port(&self.host, self.port);
        let head = format!(
            "POST {path} HTTP/1.1\r\nhost: {address}\r\ncontent-type: application/json\r\naccept: application/json\r\nauthorization: Bearer {token}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let mut request = head.into_bytes();
        request.extend_from_slice(&body);
        let response = read_context_metadata_response(self, &request, MAX_CONTEXT_METADATA_BYTES);
        ollama_discovery(response)
    }

    /// Returns the vendor model string sent on the wire.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Whether this adapter can replay typed background child results.
    pub fn supports_child_completion(&self) -> bool {
        self.protocol == ProtocolKind::ChatCompletions
    }

    /// Returns true when this adapter bridges through TLS (`https`).
    #[must_use]
    pub fn uses_tls(&self) -> bool {
        self.use_tls
    }

    /// Encodes one turn as a Chat Completions body, always streaming: the
    /// SSE wire is parsed incrementally for cancellation responsiveness and
    /// aggregated into one validated batch (see [`ProviderPort::stream`]).
    fn request_body(&self, request: &ModelRequest) -> Result<Value, ProviderEvent> {
        if request.continuation().is_some() {
            return Err(provider_error(
                ErrorCategory::UnsupportedCapability,
                "provider does not accept opaque continuation state",
            ));
        }
        validate_conversation(request.conversation())?;
        if self.protocol != ProtocolKind::ChatCompletions {
            return protocol_request_body(self.protocol, &self.model, request);
        }
        let mut messages = Vec::new();
        if let Some(instructions) = request.rendered_instructions() {
            messages.push(json!({
                "role": "system",
                "content": instructions,
            }));
        }
        messages.extend(conversation_messages(request.conversation()));
        let mut tools: Vec<Value> = Vec::new();
        for spec in request.tool_definitions() {
            let schema: Value = serde_json::from_str(spec.input_schema_json()).map_err(|_| {
                provider_error(
                    ErrorCategory::InvalidInput,
                    "provider tool schema is invalid",
                )
            })?;
            tools.push(json!({
                "type": "function",
                "function": {
                    "name": spec.id().name(),
                    "description": spec.description(),
                    "parameters": schema,
                }
            }));
        }
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
            "max_tokens": output_token_limit(request),
        });
        // Vireonix Auto can emit an additional choice after the terminal SSE
        // chunk. Request a single validated response instead of accepting
        // ambiguous tool calls or relaxing the streaming parser.
        if self.credential.is_none() && self.host == "vireonix.ai" {
            body["stream"] = Value::Bool(false);
            body.as_object_mut()
                .expect("chat request")
                .remove("stream_options");
        }
        if let Some(effort) = request.reasoning_effort().or(self.task_reasoning_effort) {
            if self.is_deepseek_endpoint() {
                match effort {
                    nxa_core::ReasoningEffort::Disabled => {
                        body["thinking"] = json!({"type": "disabled"});
                    }
                    nxa_core::ReasoningEffort::Low => {
                        body["thinking"] = json!({"type": "enabled"});
                        body["reasoning_effort"] = json!("low");
                    }
                }
            } else if self.is_ollama_endpoint()
                || (self.supports_go_low_effort() && effort == nxa_core::ReasoningEffort::Low)
            {
                body["reasoning_effort"] = Value::String(effort.as_str().to_owned());
            }
        }
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools);
            body["tool_choice"] = Value::String("auto".to_owned());
        }
        Ok(body)
    }

    /// Performs one blocking exchange, honouring cancellation and the run
    /// deadline between read quanta. Plain `http` goes over direct TCP;
    /// `https` uses the platform's verified TLS transport; the
    /// credential resolves before either path opens anything.
    ///
    /// SSE replies stream provisional text and usage through `sink` as chunks
    /// arrive; candidates and the terminal event arrive only in the returned
    /// batch. The returned batch keeps the stable aggregated shape no matter
    /// how the wire was fragmented.
    fn stream_with_sink_impl(
        &self,
        body: &[u8],
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        if context.is_cancelled() {
            return vec![provider_error(
                ErrorCategory::Cancelled,
                "provider call was cancelled",
            )];
        }
        let deadline = Some(call_deadline(
            context.deadline(),
            &self.operational_settings,
            Instant::now(),
        ));
        if deadline.is_some_and(|at| Instant::now() >= at) {
            return vec![provider_error(
                ErrorCategory::Timeout,
                "provider deadline elapsed before send",
            )];
        }
        let extra_headers = match self.opencode_go_headers(request) {
            Ok(headers) => headers,
            Err(failure) => return vec![failure],
        };
        let token = match self.resolved_credential() {
            Some(token) => token,
            None if self.credential.is_none() => String::new(),
            None => {
                return vec![provider_error(
                    ErrorCategory::Authentication,
                    "provider credential is unavailable",
                )];
            }
        };
        if token.bytes().any(|byte| byte.is_ascii_control()) {
            return vec![provider_error(
                ErrorCategory::Authentication,
                "provider credential contains invalid header control characters",
            )];
        }
        let path = format!(
            "{}{}",
            self.base_path,
            protocol_path(self.protocol, &self.base_path)
        );
        let address = join_host_port(&self.host, self.port);
        let auth = match self.protocol {
            ProtocolKind::ChatCompletions if self.credential.is_none() => String::new(),
            ProtocolKind::AnthropicMessages => {
                format!("x-api-key: {token}\r\nanthropic-version: 2023-06-01\r\n")
            }
            ProtocolKind::ChatCompletions | ProtocolKind::OpenAiResponses => {
                format!("authorization: Bearer {token}\r\n")
            }
        };
        let head = format!(
            "POST {path} HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\naccept: text/event-stream, application/json\r\ncontent-length: {}\r\n{auth}{extra_headers}connection: close\r\n\r\n",
            address,
            body.len(),
        );
        #[cfg(unix)]
        let bridge_socket = self.bridge_socket_path();
        let recover_missing_tool_id = self.is_deepseek_endpoint();
        retry_exchange(
            &self.operational_settings,
            context,
            deadline,
            sink,
            |tracked_sink| {
                if self.use_tls {
                    #[cfg(unix)]
                    if let Some(socket) = bridge_socket.as_deref() {
                        return match bridge_transport::spawn_provider_bridge(
                            socket,
                            head.as_bytes(),
                            body,
                            context,
                            deadline,
                            quantum_for(deadline),
                        ) {
                            Ok(mut source) => stream_response(
                                &mut source,
                                deadline,
                                context,
                                tracked_sink,
                                self.protocol,
                                recover_missing_tool_id,
                            ),
                            Err(failure) => vec![failure],
                        };
                    }
                    match spawn_tls(
                        &self.host,
                        self.port,
                        head.as_bytes(),
                        body,
                        context,
                        deadline,
                        Duration::from_secs(self.operational_settings.connect_timeout_seconds),
                    ) {
                        Ok(mut source) => stream_response(
                            &mut source,
                            deadline,
                            context,
                            tracked_sink,
                            self.protocol,
                            recover_missing_tool_id,
                        ),
                        Err(failure) => vec![failure],
                    }
                } else {
                    let connect_timeout =
                        Duration::from_secs(self.operational_settings.connect_timeout_seconds);
                    let connect_by = Instant::now() + connect_timeout;
                    match connect_plain(
                        &self.host,
                        self.port,
                        context,
                        deadline,
                        Some(connect_by),
                        connect_timeout,
                    ) {
                        Ok(mut stream) => {
                            if let Err(failure) =
                                write_request(&mut stream, head.as_bytes(), body, context, deadline)
                            {
                                return vec![failure];
                            }
                            let mut source = TcpSource {
                                stream: &mut stream,
                            };
                            stream_response(
                                &mut source,
                                deadline,
                                context,
                                tracked_sink,
                                self.protocol,
                                recover_missing_tool_id,
                            )
                        }
                        Err(failure) => vec![failure],
                    }
                }
            },
            wait_before_retry,
        )
    }

    fn opencode_go_headers(&self, request: &ModelRequest) -> Result<String, ProviderEvent> {
        if !self.use_tls
            || self.port != 443
            || !self.host.eq_ignore_ascii_case("opencode.ai")
            || self.base_path != "/inference/go/openai/v1"
            || self.protocol != ProtocolKind::ChatCompletions
        {
            return Ok(String::new());
        }
        let session = request.session().ok_or_else(|| {
            provider_error(
                ErrorCategory::InvalidInput,
                "OpenCode Go requires a conversation session identity",
            )
        })?;
        Ok(format!(
            "user-agent: nxa/{}\r\nx-opencode-session: {}\r\n",
            env!("CARGO_PKG_VERSION"),
            session.as_str()
        ))
    }
}

#[cfg(test)]
mod diagnostic_tests;

const CONTEXT_DISCOVERY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const CONTEXT_DISCOVERY_NEGATIVE_TTL: Duration = Duration::from_secs(5 * 60);
const CONTEXT_DISCOVERY_CACHE_LIMIT: usize = 64;

struct CachedContextWindow {
    window: Option<u32>,
    expires: Instant,
}

static CONTEXT_DISCOVERY_CACHE: OnceLock<Mutex<HashMap<String, CachedContextWindow>>> =
    OnceLock::new();

const MAX_CONCURRENT_ADDRESS_LOOKUPS: usize = 16;
static ACTIVE_ADDRESS_LOOKUPS: Mutex<usize> = Mutex::new(0);

struct SetupWorkerSlot(&'static Mutex<usize>);

impl SetupWorkerSlot {
    fn acquire(counter: &'static Mutex<usize>, limit: usize) -> Option<Self> {
        let mut active = counter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *active >= limit {
            return None;
        }
        *active += 1;
        Some(Self(counter))
    }
}

impl Drop for SetupWorkerSlot {
    fn drop(&mut self) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
    }
}

#[cfg(test)]
mod catalog_tests;

/// One pollable response-byte source behind either transport.
trait ChunkSource {
    /// Returns the next response bytes, an empty vector when the quantum
    /// elapsed without bytes, or `None` on clean EOF. Cancellation and
    /// deadlines surface as terminal failures, never silent stalls.
    fn next_chunk(
        &mut self,
        quantum: Duration,
        deadline: Option<Instant>,
        context: &ProviderContext,
    ) -> Result<Option<Vec<u8>>, ProviderEvent>;
}

/// Direct-TCP source: socket read timeouts drive the quantum.
struct TcpSource<'a> {
    stream: &'a mut TcpStream,
}

impl ChunkSource for TcpSource<'_> {
    fn next_chunk(
        &mut self,
        quantum: Duration,
        deadline: Option<Instant>,
        context: &ProviderContext,
    ) -> Result<Option<Vec<u8>>, ProviderEvent> {
        check_live(context, deadline)?;
        self.stream
            .set_read_timeout(Some(quantum.max(Duration::from_millis(1))))
            .map_err(|_| provider_error(ErrorCategory::Protocol, "provider response failed"))?;
        let mut chunk = [0u8; 8192];
        match self.stream.read(&mut chunk) {
            Ok(0) => Ok(None),
            Ok(read) => Ok(Some(chunk[..read].to_vec())),
            Err(error)
                if error.kind() == std::io::ErrorKind::TimedOut
                    || error.kind() == std::io::ErrorKind::WouldBlock =>
            {
                check_live(context, deadline)?;
                Ok(Some(Vec::new()))
            }
            Err(_) => Err(retryable_phase_error(
                ErrorCategory::Protocol,
                "provider response failed",
                "tcp_read",
            )),
        }
    }
}

/// TLS-helper source: a pump thread forwards child-stdout bytes so the
/// driver keeps its quantum discipline even though child pipes expose no
/// read timeout. Dropping the source terminates the helper.
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
struct TlsSource {
    receiver: mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
    child: Child,
    started: Instant,
    first_byte: bool,
    connect_timeout: Duration,
    security_receiver: mpsc::Receiver<bool>,
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
impl Drop for TlsSource {
    fn drop(&mut self) {
        kill_child(&mut self.child);
    }
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
impl ChunkSource for TlsSource {
    fn next_chunk(
        &mut self,
        quantum: Duration,
        deadline: Option<Instant>,
        context: &ProviderContext,
    ) -> Result<Option<Vec<u8>>, ProviderEvent> {
        check_live(context, deadline)?;
        match self
            .receiver
            .recv_timeout(quantum.max(Duration::from_millis(1)))
        {
            Ok(Ok(chunk)) => {
                self.first_byte = false;
                Ok(Some(chunk))
            }
            Ok(Err(_)) => Err(retryable_phase_error(
                ErrorCategory::Protocol,
                "provider response failed",
                "tls_read",
            )),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                check_live(context, deadline)?;
                if self.first_byte && self.started.elapsed() >= self.connect_timeout {
                    return Err(connect_failure());
                }
                Ok(Some(Vec::new()))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => loop {
                check_live(context, deadline)?;
                match self
                    .security_receiver
                    .recv_timeout(quantum_for(deadline).max(Duration::from_millis(1)))
                {
                    Ok(true) => {
                        return Err(provider_error(
                            ErrorCategory::Protocol,
                            "TLS verification failed",
                        ));
                    }
                    Ok(false) => return Ok(None),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => {
                        return Err(provider_error(
                            ErrorCategory::Protocol,
                            "TLS helper diagnostics failed",
                        ));
                    }
                }
            },
        }
    }
}

/// Aggregated SSE turn state shared by the batch and live parsers.
#[derive(Default)]
struct SseAccum {
    text: String,
    /// Thinking trace to echo on later turns and include in the final batch.
    reasoning: String,
    fragments: BTreeMap<u64, SseCall>,
    reason: String,
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
}

/// What one `data:` JSON chunk contributed, for provisional sink delivery.
struct SseApplied {
    content: String,
    reasoning: String,
    usage_present: bool,
}

struct MessageBlock {
    value: Value,
    open: bool,
}

/// Bounded event accumulator for the Responses and Messages SSE dialects.
/// Terminal events are authoritative; only text deltas reach the provisional
/// sink before the completed batch validates.
struct ProtocolSseLive {
    protocol: ProtocolKind,
    dechunker: Option<Dechunker>,
    buf: Vec<u8>,
    raw_bytes: usize,
    records: usize,
    // Only streamed arguments count toward the response budget. The terminal
    // Responses object or Messages block supplies the authoritative identity.
    calls: Vec<(u64, String)>,
    blocks: BTreeMap<u64, MessageBlock>,
    response_text: String,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    stop_reason: Option<String>,
}

impl ProtocolSseLive {
    fn arguments(&mut self, index: u64) -> Result<&mut String, Vec<ProviderEvent>> {
        let slot = match self.calls.iter().position(|(key, _)| *key == index) {
            Some(slot) => slot,
            None => {
                let slot = self.calls.len();
                if slot >= MAX_SSE_TOOL_IDENTITIES {
                    return Err(too_many_tool_identities());
                }
                self.calls.push((index, String::new()));
                slot
            }
        };
        Ok(&mut self.calls[slot].1)
    }

    fn new(chunked: bool, protocol: ProtocolKind) -> Self {
        Self {
            protocol,
            dechunker: chunked.then(Dechunker::new),
            buf: Vec::new(),
            raw_bytes: 0,
            records: 0,
            calls: Vec::new(),
            blocks: BTreeMap::new(),
            response_text: String::new(),
            input_tokens: None,
            output_tokens: None,
            cache_read_input_tokens: None,
            cache_write_input_tokens: None,
            stop_reason: None,
        }
    }

    fn feed(
        &mut self,
        bytes: &[u8],
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Result<Option<Vec<ProviderEvent>>, Vec<ProviderEvent>> {
        let too_large = || {
            vec![provider_error(
                ErrorCategory::ResourceLimit,
                "provider response is too large",
            )]
        };
        self.raw_bytes = self.raw_bytes.saturating_add(bytes.len());
        if self.raw_bytes > MAX_STREAM_WIRE_BYTES {
            return Err(too_large());
        }
        if let Some(dechunker) = self.dechunker.as_mut() {
            let mut clean = Vec::new();
            dechunker.feed(bytes, &mut clean).map_err(|()| {
                vec![provider_error(
                    ErrorCategory::Protocol,
                    "provider response failed",
                )]
            })?;
            self.buf.extend_from_slice(&clean);
        } else {
            self.buf.extend_from_slice(bytes);
        }
        if self.buf.len() > MAX_SSE_RECORD_BYTES {
            return Err(too_large());
        }
        while let Some(line) = take_line(&mut self.buf) {
            let line = String::from_utf8_lossy(&line);
            let Some(payload) = line.trim().strip_prefix("data:") else {
                continue;
            };
            let payload = payload.trim();
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            self.records = self.records.saturating_add(1);
            if self.records > MAX_SSE_RECORDS {
                return Err(vec![provider_error(
                    ErrorCategory::ResourceLimit,
                    "provider response has too many stream records",
                )]);
            }
            let event: Value = serde_json::from_str(payload).map_err(|_| {
                vec![provider_error(
                    ErrorCategory::Protocol,
                    "provider reply is not valid JSON",
                )]
            })?;
            match self.protocol {
                ProtocolKind::OpenAiResponses => {
                    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
                    match kind {
                        "response.output_text.delta" => {
                            if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                                self.response_text.push_str(delta);
                                sink(ProviderEvent::TextDelta {
                                    item_key: "item-0".to_owned(),
                                    text: delta.to_owned(),
                                });
                            }
                        }
                        "response.output_item.added" => {
                            let index = event.get("output_index").and_then(Value::as_u64);
                            let item = event.get("item");
                            if item.is_some_and(|item| {
                                item.get("type").and_then(Value::as_str) == Some("reasoning")
                            }) {
                                return Err(vec![provider_error(
                                    ErrorCategory::UnsupportedCapability,
                                    "Responses reasoning items cannot be replayed faithfully",
                                )]);
                            }
                            if let (Some(index), Some(item)) = (index, item)
                                && item.get("type").and_then(Value::as_str) == Some("function_call")
                            {
                                *self.arguments(index)? = item
                                    .get("arguments")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_owned();
                            }
                        }
                        "response.function_call_arguments.delta" => {
                            let index = event.get("output_index").and_then(Value::as_u64);
                            if let Some(index) = index {
                                let arguments = self.arguments(index)?;
                                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                                    arguments.push_str(delta);
                                }
                            }
                        }
                        kind if kind.contains("reasoning") => {
                            return Err(vec![provider_error(
                                ErrorCategory::UnsupportedCapability,
                                "Responses reasoning items cannot be replayed faithfully",
                            )]);
                        }
                        "response.completed" | "response.incomplete" => {
                            let response = event.get("response").unwrap_or(&event);
                            return Ok(Some(events_for_responses(response)));
                        }
                        "response.failed" | "error" => {
                            return Ok(Some(vec![provider_error(
                                ErrorCategory::Protocol,
                                "provider response failed",
                            )]));
                        }
                        _ => {}
                    }
                }
                ProtocolKind::AnthropicMessages => {
                    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
                    match kind {
                        "message_start" => {
                            self.input_tokens = event
                                .pointer("/message/usage/input_tokens")
                                .and_then(Value::as_u64);
                            self.cache_read_input_tokens = event
                                .pointer("/message/usage/cache_read_input_tokens")
                                .and_then(Value::as_u64);
                            self.cache_write_input_tokens = event
                                .pointer("/message/usage/cache_creation_input_tokens")
                                .and_then(Value::as_u64);
                        }
                        "content_block_start" => {
                            let (Some(index), Some(block)) = (
                                event.get("index").and_then(Value::as_u64),
                                event.get("content_block").filter(|block| block.is_object()),
                            ) else {
                                return Err(vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider content block start is invalid",
                                )]);
                            };
                            if self.blocks.contains_key(&index) {
                                return Err(vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider content block index is repeated",
                                )]);
                            }
                            if matches!(
                                block.get("type").and_then(Value::as_str),
                                Some("thinking" | "redacted_thinking")
                            ) {
                                return Err(vec![provider_error(
                                    ErrorCategory::UnsupportedCapability,
                                    "Messages thinking blocks cannot be replayed faithfully",
                                )]);
                            }
                            let value = if block.get("type").and_then(Value::as_str) == Some("text")
                            {
                                json!({"type":"text","text":""})
                            } else {
                                if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                                    self.arguments(index)?;
                                }
                                block.clone()
                            };
                            self.blocks
                                .insert(index, MessageBlock { value, open: true });
                        }
                        "content_block_delta" => {
                            let (Some(index), Some(delta)) = (
                                event.get("index").and_then(Value::as_u64),
                                event.get("delta").filter(|delta| delta.is_object()),
                            ) else {
                                return Err(vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider content block delta is invalid",
                                )]);
                            };
                            let Some(block) =
                                self.blocks.get_mut(&index).filter(|block| block.open)
                            else {
                                return Err(vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider content block delta has no open block",
                                )]);
                            };
                            let invalid_delta = || {
                                vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider content block delta does not match its block or has invalid fields",
                                )]
                            };
                            let block = &mut block.value;
                            match (
                                block.get("type").and_then(Value::as_str),
                                delta.get("type").and_then(Value::as_str),
                            ) {
                                (Some("text"), Some("text_delta")) => {
                                    let text = delta
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .ok_or_else(invalid_delta)?;
                                    let existing =
                                        block.get("text").and_then(Value::as_str).unwrap_or("");
                                    block["text"] = Value::String(format!("{existing}{text}"));
                                    self.response_text.push_str(text);
                                    sink(ProviderEvent::TextDelta {
                                        item_key: "item-0".to_owned(),
                                        text: text.to_owned(),
                                    });
                                }
                                (Some("tool_use"), Some("input_json_delta")) => {
                                    let text = delta
                                        .get("partial_json")
                                        .and_then(Value::as_str)
                                        .ok_or_else(invalid_delta)?;
                                    self.calls
                                        .iter_mut()
                                        .find(|(key, _)| *key == index)
                                        .ok_or_else(invalid_delta)?
                                        .1
                                        .push_str(text);
                                }
                                _ => return Err(invalid_delta()),
                            }
                        }
                        "content_block_stop" => {
                            let Some(index) = event.get("index").and_then(Value::as_u64) else {
                                return Err(vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider content block stop is invalid",
                                )]);
                            };
                            let Some(block) =
                                self.blocks.get_mut(&index).filter(|block| block.open)
                            else {
                                return Err(vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider content block stop has no open block",
                                )]);
                            };
                            block.open = false;
                        }
                        "message_delta" => {
                            self.stop_reason = event
                                .pointer("/delta/stop_reason")
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            self.output_tokens = event
                                .pointer("/usage/output_tokens")
                                .and_then(Value::as_u64);
                            if let Some(read) = event
                                .pointer("/usage/cache_read_input_tokens")
                                .and_then(Value::as_u64)
                            {
                                self.cache_read_input_tokens = Some(read);
                            }
                            if let Some(write) = event
                                .pointer("/usage/cache_creation_input_tokens")
                                .and_then(Value::as_u64)
                            {
                                self.cache_write_input_tokens = Some(write);
                            }
                        }
                        "message_stop" => {
                            if self.blocks.values().any(|block| block.open) {
                                return Err(vec![provider_error(
                                    ErrorCategory::Protocol,
                                    "provider message ended with open content blocks",
                                )]);
                            }
                            return Ok(Some(self.finish_anthropic()));
                        }
                        "error" => {
                            return Ok(Some(vec![provider_error(
                                ErrorCategory::Protocol,
                                "provider response failed",
                            )]));
                        }
                        _ => {}
                    }
                }
                ProtocolKind::ChatCompletions => unreachable!(),
            }
            let content_bytes = self.response_text.len().saturating_add(
                self.calls
                    .iter()
                    .map(|(_, arguments)| arguments.len())
                    .sum::<usize>(),
            );
            if content_bytes > MAX_RESPONSE_BYTES {
                return Err(too_large());
            }
        }
        Ok(None)
    }

    fn finish_anthropic(&mut self) -> Vec<ProviderEvent> {
        let mut content = Vec::new();
        for (index, entry) in std::mem::take(&mut self.blocks) {
            let mut block = entry.value;
            if block.get("type").and_then(Value::as_str) == Some("tool_use")
                && let Some((_, arguments)) = self.calls.iter().find(|(key, _)| *key == index)
                && !arguments.is_empty()
            {
                let Ok(input) = serde_json::from_str::<Value>(arguments) else {
                    return vec![provider_error(
                        ErrorCategory::Protocol,
                        "provider tool arguments are invalid",
                    )];
                };
                block["input"] = input;
            }
            content.push(block);
        }
        events_for_anthropic(&json!({
            "type":"message",
            "content":content,
            "stop_reason":self.stop_reason,
            "usage":{
                "input_tokens":self.input_tokens,
                "output_tokens":self.output_tokens,
                "cache_read_input_tokens":self.cache_read_input_tokens,
                "cache_creation_input_tokens":self.cache_write_input_tokens
            },
        }))
    }
}

/// Incremental SSE parser: de-chunks when the head declares chunked framing,
/// splits complete lines, folds them into [`SseAccum`], and delivers
/// provisional text, reasoning, and usage through the sink as chunks arrive. Tool-call
/// fragments never touch the sink: previews only make sense against the
/// finalized item keys. Returns the authoritative batch once `[DONE]`
/// completes the turn; a strict terminator is required, EOF without one is
/// a truncation failure.
struct SseLive {
    dechunker: Option<Dechunker>,
    buf: Vec<u8>,
    acc: SseAccum,
    last_usage: (Option<u64>, Option<u64>, Option<u64>, Option<u64>),
    raw_bytes: usize,
    records: usize,
    recover_missing_tool_id: bool,
}

#[cfg(test)]
mod cache_usage_tests;

#[cfg(test)]
mod live_reasoning_tests;

#[cfg(test)]
mod deepseek_stream_tests;

impl SseLive {
    fn new(chunked: bool, recover_missing_tool_id: bool) -> Self {
        Self {
            dechunker: chunked.then(Dechunker::new),
            buf: Vec::new(),
            acc: SseAccum::default(),
            last_usage: (None, None, None, None),
            raw_bytes: 0,
            records: 0,
            recover_missing_tool_id,
        }
    }

    fn feed(
        &mut self,
        bytes: &[u8],
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Result<Option<Vec<ProviderEvent>>, Vec<ProviderEvent>> {
        let too_large = || {
            vec![provider_error(
                ErrorCategory::ResourceLimit,
                "provider response is too large",
            )]
        };
        self.raw_bytes = self.raw_bytes.saturating_add(bytes.len());
        if self.raw_bytes > MAX_STREAM_WIRE_BYTES {
            return Err(too_large());
        }
        if let Some(dechunker) = self.dechunker.as_mut() {
            let mut clean = Vec::new();
            dechunker.feed(bytes, &mut clean).map_err(|()| {
                vec![provider_error(
                    ErrorCategory::Protocol,
                    "provider response failed",
                )]
            })?;
            self.buf.extend_from_slice(&clean);
        } else {
            self.buf.extend_from_slice(bytes);
        }
        if self.buf.len() > MAX_SSE_RECORD_BYTES {
            return Err(too_large());
        }
        while let Some(line) = take_line(&mut self.buf) {
            let text = String::from_utf8_lossy(&line);
            let line = text.trim();
            let Some(payload) = line.strip_prefix("data:") else {
                continue;
            };
            let payload = payload.trim();
            if payload == "[DONE]" {
                return Ok(Some(finalize_sse(&self.acc, self.recover_missing_tool_id)));
            }
            if payload.is_empty() {
                continue;
            }
            self.records = self.records.saturating_add(1);
            if self.records > MAX_SSE_RECORDS {
                return Err(vec![provider_error(
                    ErrorCategory::ResourceLimit,
                    "provider response has too many stream records",
                )]);
            }
            let applied = apply_sse_data(&mut self.acc, payload, true)?;
            if !applied.content.is_empty() {
                sink(ProviderEvent::TextDelta {
                    item_key: "item-0".to_owned(),
                    text: applied.content,
                });
            }
            if !applied.reasoning.is_empty() {
                sink(ProviderEvent::ReasoningDelta {
                    text: applied.reasoning,
                });
            }
            let usage = (
                self.acc.input,
                self.acc.output,
                self.acc.cache_read,
                self.acc.cache_write,
            );
            if applied.usage_present && usage != self.last_usage {
                self.last_usage = usage;
                sink(ProviderEvent::Usage(
                    Usage::new(usage.0, usage.1, UsageFinality::Provisional)
                        .with_cache(usage.2, usage.3),
                ));
            }
            if self.acc.text.len()
                + self.acc.reasoning.len()
                + self
                    .acc
                    .fragments
                    .values()
                    .map(|call| call.arguments.len())
                    .sum::<usize>()
                > MAX_RESPONSE_BYTES
            {
                return Err(too_large());
            }
        }
        Ok(None)
    }
}

/// Incremental `Transfer-Encoding: chunked` decoder. Framing violations fail
/// the turn; bytes past the terminal zero-chunk (trailers) are ignored.
struct Dechunker {
    state: DechunkState,
}

enum DechunkState {
    Size(Vec<u8>),
    Data(usize),
    DataCrlf(u8),
    Done,
}

impl Dechunker {
    fn new() -> Self {
        Self {
            state: DechunkState::Size(Vec::new()),
        }
    }

    fn feed(&mut self, bytes: &[u8], out: &mut Vec<u8>) -> Result<(), ()> {
        let mut cursor = 0;
        while cursor < bytes.len() {
            match &mut self.state {
                DechunkState::Done => return Ok(()),
                DechunkState::Size(line) => {
                    while cursor < bytes.len() {
                        let byte = bytes[cursor];
                        cursor += 1;
                        line.push(byte);
                        if byte == b'\n' {
                            break;
                        }
                        if line.len() > 64 {
                            return Err(());
                        }
                    }
                    if line.last() != Some(&b'\n') {
                        return Ok(());
                    }
                    let text = std::str::from_utf8(line).map_err(|_| ())?;
                    let text = text.trim();
                    let size_text = text.split(';').next().unwrap_or("").trim();
                    let size = usize::from_str_radix(size_text, 16).map_err(|_| ())?;
                    if size == 0 {
                        self.state = DechunkState::Done;
                        return Ok(());
                    }
                    if out.len().saturating_add(size) > MAX_STREAM_WIRE_BYTES {
                        return Err(());
                    }
                    self.state = DechunkState::Data(size);
                }
                DechunkState::Data(remaining) => {
                    let take = (*remaining).min(bytes.len() - cursor);
                    if out.len().saturating_add(take) > MAX_RESPONSE_BYTES {
                        return Err(());
                    }
                    out.extend_from_slice(&bytes[cursor..cursor + take]);
                    cursor += take;
                    *remaining -= take;
                    if *remaining == 0 {
                        self.state = DechunkState::DataCrlf(0);
                    }
                }
                DechunkState::DataCrlf(seen) => {
                    let expect = if *seen == 0 { b'\r' } else { b'\n' };
                    if bytes[cursor] != expect {
                        return Err(());
                    }
                    cursor += 1;
                    *seen += 1;
                    if *seen == 2 {
                        self.state = DechunkState::Size(Vec::new());
                    }
                }
            }
        }
        Ok(())
    }
}

/// One streamed tool-call assembly slot, keyed by chunk index.
#[derive(Default)]
struct SseCall {
    id: String,
    name: String,
    arguments: String,
}

impl ProviderPort for OpenAiProvider {
    fn can_reduce_reasoning(&self, _run: &nxa_core::RunId) -> bool {
        self.task_reasoning_effort.is_none()
            && (self.is_deepseek_endpoint() || self.supports_go_low_effort())
    }

    fn context_management(&self) -> nxa_core::ContextManagementSettings {
        self.context_management
    }

    fn context_management_for_run(
        &self,
    ) -> (
        nxa_core::ContextManagementSettings,
        Option<nxa_core::ContextWindowDiscovery>,
    ) {
        let mut settings = self.context_management;
        let Some(cache) = &self.discovered_window else {
            return (settings, None);
        };
        if settings.window.is_some() {
            return (settings, None);
        }
        if let Some(window) = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .copied()
        {
            settings.window = Some(window);
            return (settings, None);
        }
        let cache = cache.clone();
        let adapter = self.clone();
        (
            settings,
            Some(Box::new(move || {
                if let Some(window) = cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .copied()
                {
                    return Some(window);
                }
                let window = adapter
                    .clone()
                    .discover_context_management()
                    .context_management
                    .window;
                // Keep only a definitive answer. A failed lookup must be
                // retried by the next run instead of pinning this session to
                // an unknown window forever.
                if window.is_some() {
                    *cache
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = window;
                }
                window
            })),
        )
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            text: true,
            streaming: true,
            tool_calls: true,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }

    fn reasoning_replay_policy(&self) -> nxa_core::ReasoningReplayPolicy {
        match self.protocol {
            ProtocolKind::ChatCompletions => {
                if self.model.to_ascii_lowercase().contains("deepseek") {
                    // DeepSeek thinking-style Chat Completions deployments
                    // require echoed reasoning_content across tool turns.
                    nxa_core::ReasoningReplayPolicy::Required
                } else {
                    nxa_core::ReasoningReplayPolicy::RecentTurns { turns: 2 }
                }
            }
            ProtocolKind::OpenAiResponses | ProtocolKind::AnthropicMessages => {
                // These adapters cannot replay textual reasoning items; retain
                // no old traces rather than failing on unsupported context.
                nxa_core::ReasoningReplayPolicy::Omit
            }
        }
    }

    fn summary_max_output_tokens(&self) -> Option<u32> {
        self.summary_max_output_tokens
    }

    fn summary_context_management(&self) -> Option<nxa_core::ContextManagementSettings> {
        self.summary_provider
            .as_ref()
            .map(|summary| summary.context_management)
    }

    fn stream_summary(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
    ) -> Vec<ProviderEvent> {
        match &self.summary_provider {
            Some(summary) => summary.stream(request, context),
            None => self.stream(request, context),
        }
    }

    fn stream_summary_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        match &self.summary_provider {
            Some(summary) => summary.stream_with_sink(request, context, sink),
            None => self.stream_with_sink(request, context, sink),
        }
    }

    fn supports_incremental_summary_streaming(&self) -> bool {
        match &self.summary_provider {
            Some(summary) => summary.supports_incremental_streaming(),
            None => self.supports_incremental_streaming(),
        }
    }

    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        self.stream_with_sink(request, context, &|_| {})
    }

    fn supports_incremental_streaming(&self) -> bool {
        true
    }

    fn adapter_identity(&self) -> &str {
        match self.protocol {
            ProtocolKind::ChatCompletions => "openai-chat-completions-v1",
            ProtocolKind::OpenAiResponses => "openai-responses-v1",
            ProtocolKind::AnthropicMessages => "anthropic-messages-v1",
        }
    }

    fn continuation_scope(&self, profile: &str) -> String {
        profile.to_owned()
    }

    fn stream_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        if context.is_cancelled() {
            return vec![provider_error(
                ErrorCategory::Cancelled,
                "provider call was cancelled",
            )];
        }
        let body_value = match self.request_body(request) {
            Ok(body_value) => body_value,
            Err(failure) => return vec![failure],
        };
        let body = serde_json::to_vec(&body_value).unwrap_or_default();
        if body.is_empty() {
            return vec![provider_error(
                ErrorCategory::Internal,
                "provider request could not be encoded",
            )];
        }
        self.stream_with_sink_impl(&body, request, context, sink)
    }
}

#[cfg(test)]
mod saved_key_tests;

#[cfg(test)]
mod opencode_go_tests;

#[cfg(test)]
mod reasoning_effort_tests;

#[cfg(test)]
mod retry_policy_tests;

/// Regression coverage for the append-only request shape that provider prompt
/// caching depends on. These inspect the encoded body, because assistant-item
/// merging and protocol conversion happen after the runtime builds its view.
#[cfg(test)]
mod prompt_cache_tests;
