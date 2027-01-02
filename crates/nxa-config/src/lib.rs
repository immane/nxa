//! `nxa-config`: typed user configuration with file persistence.
//!
//! This crate owns the user and operational representations
//! [05-configuration](../docs/contracts/05-configuration.md) requires:
//! provider profiles, model entries, favourite models, and recently used
//! models, stored as one versioned JSON document. Operational settings use
//! separate layered JSONC documents (see [`settings`]). It does NOT cover tool
//! registrations, plugin profiles, or session policy; those
//! stay with their owning slices until each selects its representation.
//!
//! # Secrets
//!
//! Credentials are references, never values. A provider carries
//! [`CredentialRef::EnvVar`] or [`CredentialRef::Stored`], resolved only for
//! the selected integration when needed via [`resolve_credential`]. The configuration format has no field
//! that can hold a secret value, so none can be written, logged, or echoed
//! by construction; error messages are static and never interpolate
//! caller text.
//!
//! # File format (revision 2, with revision 1 migration)
//!
//! ```json
//! {
//!   "revision": 2,
//!   "providers": [
//!     {
//!       "id": "anthropic-main",
//!       "display_name": "Anthropic (direct)",
//!       "adapter": "direct",
//!       "protocol": "anthropic_messages",
//!       "endpoint": "https://api.anthropic.com",
//!       "credential": {"env": "ANTHROPIC_API_KEY"},
//!       "default_model": "claude-sonnet"
//!     }
//!   ],
//!   "models": [
//!     {"id": "sonnet", "provider": "anthropic-main", "name": "claude-sonnet-4-5"}
//!   ],
//!   "favourites": ["sonnet"],
//!   "recent": ["sonnet"]
//! }
//! ```
//!
//! Revision 1 documents migrate to `chat_completions`; unknown fields,
//! duplicate keys, unsupported revisions, oversize documents, and dangling
//! references are explicit errors, never silent repairs.
//! A missing file is NOT an error: [`load`] returns `None` and the caller
//! falls back to [`UserConfig::default_config`].
//!
//! Optional global `context_management` configures `trigger_percent` (80),
//! `target_percent` (10), `strategy` (`"summarize"` or `"truncate"`), and the
//! optional `summary_model` / `summary_max_output_tokens` overrides. When the
//! selected summary model or provider is unavailable at run time the session
//! model is used as the documented fallback. `background_summary: true` opts
//! into a pre-threshold held summary; unused held summaries still consume
//! provider tokens and can affect prompt-cache reuse.
//! Omitted policy fields use those defaults; percentages must satisfy
//! `0 < target_percent < trigger_percent < 100`. Model entries may override
//! the policy with their own `context_management` object. Providers and models
//! may set a positive `context_window_tokens` (`u32`); the provider limit is
//! only for its `default_model`, never a blanket limit for all its models.
//! Model entries alone may set `max_output_tokens` to a positive `u32`, strictly
//! below their resolved context window when known. This task-generation cap also
//! raises output headroom above the legacy reserve when necessary; omission
//! leaves the generation cap unset and preserves the legacy reserve.
//! [`UserConfig::context_management_for`] resolves these settings without
//! discovery, token estimation, or automatic compaction. Absent optional fields
//! preserve existing behavior and canonical output; explicit null is invalid.
//!
//! # Dependency justification
//!
//! `nxa-core` supplies validated context-management types. `nxa-validation`
//! supplies strict duplicate-rejecting user-JSON parsing. `serde_json` owns
//! the JSON representation; typed operational settings also accept JSON comments.
//! Filesystem access is confined to loading, saving, and the private,
//! owner-only diagnostics log; user saves are atomic.
//! No network, discovery, or plugin launch occurs during loading.

#![forbid(unsafe_code)]

pub mod diagnostics;
pub mod model;
pub mod presets;
pub mod projects;
pub mod settings;
pub mod store;
pub mod tui_preferences;
pub mod tui_settings;

pub use diagnostics::{DiagnosticLog, default_data_dir};
pub use model::{
    AdapterKind, AgentMode, CredentialRef, ExplorationModel, ExplorationThinking, MODE_BUILD,
    MODE_PLAN, ModelEntry, ProtocolKind, ProviderProfile, SummaryModelSelection, UserConfig,
};
pub use settings::{
    EffectiveSettings, ExecutionMode, LaunchSettings, PermissionMode, ProviderSettings,
    ServerSettings, ServerToolsMode, SettingsProfile, ToolsSettings, default_base_path,
    load_settings, parse_tool_network, settings_json, settings_json_with_execution,
};
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
pub use store::WindowsConfigStore;
pub use store::{
    CONFIG_ENV_VAR, CONFIG_FILE_NAME, ConfigError, ConfigErrorKind, MAX_CREDENTIAL_BYTES,
    UpdateError, credentials_path, default_path, default_path_with, load, remove_stored_credential,
    remove_stored_credential_at, resolve_credential, resolve_credential_at, resolve_path,
    resolve_path_with, resolve_with, save, store_stored_credential, store_stored_credential_at,
    summary, update,
};
pub use tui_preferences::{
    TUI_SESSION_SOURCE_ENV, TUI_SHARED_DEFAULT_PROJECT_ENV, TUI_SHARED_PROJECTS_ENV,
    TUI_SHARED_STORE_ENV, TUI_WORKSPACE_ADDED_MARKER, TUI_WORKSPACE_ONBOARD_ENV, TuiSessionConfig,
    TuiSessionSource, load_tui_session_config, resolve_tui_config_path,
};
pub use tui_settings::{ThemeSettings, TuiSettings};
