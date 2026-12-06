//! Backend-neutral launch state shared by the TUI client and its local
//! in-process backend.
//!
//! These are presentation and launch types only: no runtime, provider, tool,
//! store, or other execution implementation is referenced here.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nxa_config::DiagnosticLog;
use nxa_config::{EffectiveSettings, UserConfig};

/// Shared user configuration document plus the path it was loaded from.
#[derive(Debug)]
pub struct UserConfigDocument {
    /// The current in-memory document.
    pub config: UserConfig,
    /// The file the document was read from; `None` when no path is used.
    pub path: Option<PathBuf>,
}

/// One process-owned user configuration document shared by every slot.
pub type SharedUserConfig = Arc<Mutex<UserConfigDocument>>;

/// Wraps a document and its source path in the shared owner.
#[must_use]
pub fn shared_user_config(config: UserConfig, path: Option<PathBuf>) -> SharedUserConfig {
    Arc::new(Mutex::new(UserConfigDocument { config, path }))
}

/// Takes a short snapshot of the shared document.
#[must_use]
pub fn user_config_snapshot(shared: &SharedUserConfig) -> UserConfig {
    shared
        .lock()
        .expect("user configuration lockable")
        .config
        .clone()
}

/// How a session executes its tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Local filesystem tools (or scripted demo/test tools).
    Local,
    /// Container-backed tools.
    Container,
}

/// Backend launch configuration: everything a session needs that is not
/// owned by the execution implementation itself.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Optional bounded runtime diagnostics sink.
    pub diagnostics: Option<DiagnosticLog>,
    /// Process-owned user configuration document.
    pub user_config: SharedUserConfig,
    /// Effective operational settings resolved at startup.
    pub settings: EffectiveSettings,
    /// Model selected at startup, or `None` when nothing is configured.
    pub active_model: Option<String>,
    /// Workspace jail for real file tools.
    pub tools_root: Option<PathBuf>,
    /// Use the strict jailed-tools policy.
    pub strict_tools: bool,
    /// Local or container execution.
    pub execution: ExecutionMode,
    /// Resolved container gateway image.
    pub gateway_image: Option<String>,
    /// Resolved container workload image.
    pub workload_image: Option<String>,
    /// Scripted demo explicitly requested with `--demo`.
    pub demo: bool,
}
