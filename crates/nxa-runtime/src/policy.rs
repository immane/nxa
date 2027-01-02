//! Approval policy for the M0 single-run loop.
//!
//! Strict mode permits only scoped reads/listings/searches and the bounded
//! session-local archive reader automatically.
//! Development mode additionally permits project/temp mutations and sandboxed
//! exec, with session directory grants owned by the runtime. Strict automatic
//! execution is fail-closed: [`Policy::authorize`] accepts
//! only a canonical logical project-relative `path` for the exact M0
//! revision, and an invalid policy (wrong revision, or an auto-approved set
//! beyond the scoped read/list/search tools) is rejected by [`Policy::validate`]
//! before it can authorize or scope anything.
//!
//! Admission classification uses the host-registration [`ToolAccess`] carried
//! by the registered tool, never the tool's name alone. In strict mode a
//! mutation, process, or unclassified tool always requires confirmation; in
//! development mode the recognized concrete target still governs project/temp
//! automation. A read-only run denies every non-read category even when a
//! development grant would otherwise allow it. Classification never grants
//! scope; automatic execution still requires a validated resource
//! authorization.
//!
//! Argument text is parsed with the strict workspace validator
//! ([`nxa_validation::parse_object`]), so duplicate keys and depth, node,
//! or byte budget exhaustion are rejected even though [`nxa_core::NormalizedArgs`]
//! itself only checks object-root shape. Ambiguous JSON never reaches a
//! policy decision.
//!
//! Scope and preview text is bounded, control-escaped, and conservatively
//! redacted. An action whose complete redacted preview or resource label
//! exceeds its bound is refused with a static diagnostic: truncated text is
//! never offered for approval, because a hidden suffix could change the
//! target or command and make two distinct operations indistinguishable.
//! A refused action is denied before dispatch (not started), never silently
//! auto-executed. Redaction and marker checks are best-effort only; callers
//! must still pre-redact at the source, and a returned preview is not a
//! secret-free guarantee.
//!
//! Strict mode uses logical paths. Development mode resolves canonical host
//! paths through the shared directory policy; concrete adapters revalidate
//! them. Neither check claims race-free filesystem capabilities.

mod approval;
mod arguments;
mod authorization;
mod container;
#[cfg(test)]
mod cov_policy_private;
#[cfg(test)]
mod tests;

pub(crate) use arguments::reject_secret_text;
use arguments::*;

use nxa_core::approval::MAX_SCOPE_BYTES;
use nxa_core::commands::MAX_SUMMARY_BYTES;
use nxa_core::{
    AgentError, ApprovedScope, ErrorCategory, Limits, M0_REVISION, RetryGuidance, ToolAccess,
    ToolCall, ToolId,
};
use nxa_validation::parse_object;
use nxa_validation::serde_json::{self, Map, Value};

/// The only tool names the M0 policy may automatically authorize. This is the
/// host-owned automatic-authorization allowlist, separate from the
/// registration access category: a [`ToolAccess::Read`] tool is still refused
/// automatic execution unless it is one of these exact built-ins and its
/// arguments resolve to a valid resource scope.
const AUTO_READ_TOOLS: &[&str] = &["host_read", "host_list", "host_search", "host_archive"];

/// Placeholder replacing a redacted JSON value.
const REDACTED_VALUE: &str = "[redacted]";
/// Placeholder replacing a redacted JSON object key.
const REDACTED_KEY: &str = "[redacted-key]";

/// Case-insensitive key substrings treated as secret-bearing. Redaction is
/// deliberately conservative: over-redacting a harmless field is acceptable,
/// under-redacting a credential is not.
const SECRET_KEY_MARKERS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "credential",
    "auth",
    "bearer",
    "cookie",
    "private",
    "apikey",
    "api_key",
    "session",
    "key",
];

/// Best-effort value markers mirroring the core error net. A match rejects
/// the preview instead of displaying it; a non-match does not prove the text
/// is secret-free.
const SECRET_VALUE_MARKERS: &[&str] = &[
    "-----begin",
    "bearer ",
    "sk-",
    "akia",
    "ghp_",
    "xoxb-",
    "password=",
    "passwd=",
    "secret=",
    "api_key=",
    "apikey=",
    "client_secret",
];

/// Policy boundary: which tools need an explicit approval grant.
#[derive(Debug, Clone)]
pub struct Policy {
    auto_tools: Vec<String>,
    revision: u32,
    development: Option<nxa_permissions::DirectoryPolicy>,
    native: Option<nxa_permissions::UnrestrictedFilePolicy>,
    container: bool,
    exploration: bool,
    helper_patch: bool,
    windows_workspace: bool,
    #[cfg(feature = "session-tasks-internal")]
    session_commands: bool,
}

impl Policy {
    /// M0-test policy: `host_read`/`host_list`/`host_search`/`host_archive`
    /// are automatic, everything else requires confirmation. Revision is
    /// [`M0_REVISION`].
    #[must_use]
    pub fn m0_test() -> Self {
        Self::new(
            AUTO_READ_TOOLS
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            M0_REVISION,
        )
    }

    /// Builds a policy with an explicit auto-approved tool-name set.
    ///
    /// Compatibility constructor: it performs no validation. Use
    /// [`Self::try_new`] or call [`Self::validate`] before relying on the
    /// result; [`Self::authorize`] and [`Self::approval_scope`] themselves
    /// fail closed on an invalid policy.
    #[must_use]
    pub fn new(auto_tools: Vec<String>, revision: u32) -> Self {
        Self {
            auto_tools,
            revision,
            development: None,
            native: None,
            container: false,
            exploration: false,
            helper_patch: false,
            windows_workspace: false,
            #[cfg(feature = "session-tasks-internal")]
            session_commands: false,
        }
    }

    /// Policy for the trusted, host-composed container adapters. This grants
    /// only the fixed built-in container tool set and binds each call to the
    /// adapter's single `/workspace` scope. Read-only runs are still filtered
    /// by registration access in the runtime dispatch loop.
    #[cfg(feature = "container")]
    #[must_use]
    pub fn container() -> Self {
        Self {
            auto_tools: Vec::new(),
            revision: M0_REVISION,
            development: None,
            native: None,
            container: true,
            exploration: false,
            helper_patch: false,
            windows_workspace: false,
            #[cfg(feature = "session-tasks-internal")]
            session_commands: false,
        }
    }

    /// Host-authorized development mode. Existing constructors retain the
    /// strict policy for compatibility and security regression tests.
    pub fn development(root: &std::path::Path) -> Result<Self, AgentError> {
        let mut policy = Self::m0_test();
        policy.development = Some(
            nxa_permissions::DirectoryPolicy::new(root)
                .map_err(|message| policy_error(ErrorCategory::InvalidInput, message))?,
        );
        Ok(policy)
    }

    pub fn is_development(&self) -> bool {
        self.development.is_some()
    }

    /// Only the operator's native composition root may construct this policy.
    #[cfg(unix)]
    pub fn unrestricted(root: &std::path::Path) -> Result<Self, AgentError> {
        let mut policy = Self::m0_test();
        policy.native = Some(
            nxa_permissions::UnrestrictedFilePolicy::new(root)
                .map_err(|message| policy_error(ErrorCategory::InvalidInput, message))?,
        );
        Ok(policy)
    }

    pub fn is_unrestricted(&self) -> bool {
        self.native.is_some()
    }

    /// Enable only alongside the host's session-bound executor and task control.
    #[cfg(feature = "session-tasks-internal")]
    pub fn enable_session_commands(&mut self) {
        self.session_commands = self.is_development();
    }

    /// Authorize the create-only NTFS writer and the MXC PowerShell port
    /// bound to a Windows desktop workspace by the host. Do not use this
    /// policy with other implementations of either tool.
    #[must_use]
    pub fn windows_beta() -> Self {
        let mut policy = Self::m0_test();
        policy.windows_workspace = true;
        policy
    }

    /// Child-only dispatch to a host-bound file lease. No broker or inherited
    /// directory grant participates in the child authorization.
    pub(crate) fn helper_edit() -> Self {
        let mut policy = Self::m0_test();
        policy.helper_patch = true;
        policy
    }

    pub fn is_container(&self) -> bool {
        self.container
    }

    /// Allows the host's two project-local exploration controls without approval.
    #[must_use]
    pub fn with_exploration(mut self) -> Self {
        self.exploration = !self.container;
        self
    }

    /// Builds a validated policy, rejecting anything but the exact M0
    /// revision and the automatic read/search/archive set.
    pub fn try_new(auto_tools: Vec<String>, revision: u32) -> Result<Self, AgentError> {
        let policy = Self::new(auto_tools, revision);
        policy.validate()?;
        Ok(policy)
    }

    /// Returns the policy revision bound into approval grants.
    #[must_use]
    pub fn revision(&self) -> u32 {
        self.revision
    }
}

/// Builds a bounded scope. An over-long resource is refused with a static
/// diagnostic; the rejected text is never truncated or echoed.
fn bounded_scope(text: &str) -> Result<ApprovedScope, AgentError> {
    if text.len() > MAX_SCOPE_BYTES {
        return Err(policy_error(
            ErrorCategory::ResourceLimit,
            "tool resource scope exceeds its bound",
        ));
    }
    ApprovedScope::new(text).map_err(|_| {
        policy_error(
            ErrorCategory::Internal,
            "tool resource scope could not be built",
        )
    })
}
