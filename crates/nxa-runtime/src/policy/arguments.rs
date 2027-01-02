#[cfg(feature = "session-tasks-internal")]
use super::approval::background_scope;
use super::*;

impl Policy {
    /// Per-call decision; a tool name alone cannot decide external access.
    ///
    /// `access` is the host registration category carried by the registered
    /// tool. In strict mode a non-read category always requires approval. In
    /// development mode the recognized concrete path target still governs
    /// project/temp automation, while an unclassified or non-process tool
    /// without a recognized target requires approval. Read-only runs deny
    /// every non-read category separately at admission.
    pub fn call_requires_approval(
        &self,
        call: &ToolCall,
        directories: &[std::path::PathBuf],
        access: ToolAccess,
    ) -> Result<bool, AgentError> {
        if self.authorizes_exploration(access, call.tool()) {
            self.validate()?;
            return Ok(false);
        }
        if self.container {
            self.validate_container_call(call, access)?;
            return Ok(false);
        }
        let Some(policy) = &self.development else {
            return Ok(self.requires_approval(access, call.tool()));
        };
        if call.tool().name() == "host_archive" && access == ToolAccess::Read {
            self.authorize(call)?;
            return Ok(false);
        }
        let target = self.development_target(call)?;
        #[cfg(feature = "session-tasks-internal")]
        {
            // Background, steering, and queued follow-up starts inherit the
            // same per-call permission decision as foreground execution.
            if background_scope(call)?.is_some() && !self.session_commands {
                return Ok(true);
            }
            if self.session_commands
                && access == ToolAccess::Process
                && call.tool().name() == "task"
            {
                return Ok(false);
            }
        }
        if let Some(path) = target {
            Ok(!policy.is_automatic(&path)
                && !directories
                    .iter()
                    .any(|directory| path.starts_with(directory)))
        } else {
            // Only the concrete sandboxed built-in exec is automatic without
            // an external target. A host category alone does not authorize a
            // custom process tool or establish its resource boundary.
            Ok(access != ToolAccess::Process || call.tool().name() != "host_exec")
        }
    }
}

/// Parses the immutable argument text as a JSON object with the strict
/// workspace validator, which rejects duplicate keys and enforces depth,
/// node, and byte budgets. Diagnostics are static; the rejected text is
/// never carried.
pub(super) fn parse_object_args(call: &ToolCall) -> Result<Map<String, Value>, AgentError> {
    let value = parse_object(call.args().as_str(), Limits::MAX_ARG_ASSEMBLY_BYTES)?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(policy_error(
            ErrorCategory::InvalidInput,
            "tool arguments are not a JSON object",
        )),
    }
}
pub(super) fn invalid_project_creation() -> AgentError {
    policy_error(
        ErrorCategory::PermissionDenied,
        "project file creation requires a relative path and text content",
    )
}
/// Validates and returns a canonical logical project-relative path.
///
/// Logical scope only: no filesystem access, no symlink resolution, and no
/// check/use-race guarantee. Rejects empty paths, absolute paths, `~`
/// shorthand, parent traversal and empty components (except `.` for the jail
/// root), backslash separators or drives, Windows-invalid characters, and
/// control characters.
pub(super) fn normalize_project_path(raw: &str) -> Result<String, AgentError> {
    if raw == "." {
        return Ok(raw.to_owned());
    }
    if raw.is_empty() {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "tool path is empty",
        ));
    }
    if raw.starts_with('/') {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "tool path is absolute",
        ));
    }
    if raw.starts_with('~') {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "tool path is outside the project scope",
        ));
    }
    if raw.contains('\\') {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "tool path uses backslash separators",
        ));
    }
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool path contains invalid characters",
            ));
        }
    }
    for component in raw.split('/') {
        match component {
            "" => {
                return Err(policy_error(
                    ErrorCategory::PermissionDenied,
                    "tool path contains an empty component",
                ));
            }
            "." | ".." => {
                return Err(policy_error(
                    ErrorCategory::PermissionDenied,
                    "tool path contains a parent traversal",
                ));
            }
            _ => {}
        }
    }
    Ok(raw.to_owned())
}
/// Returns the command text from `command`/`argv`, or `None` when neither is
/// present. A present but malformed or empty value is an explicit refusal.
pub(super) fn command_argument(args: &Map<String, Value>) -> Result<Option<String>, AgentError> {
    for key in ["command", "argv"] {
        let Some(value) = args.get(key) else {
            continue;
        };
        return match value {
            Value::String(text) if !text.is_empty() => Ok(Some(text.clone())),
            Value::Array(items) if !items.is_empty() => {
                let mut parts = Vec::with_capacity(items.len());
                for item in items {
                    let Value::String(part) = item else {
                        return Err(policy_error(
                            ErrorCategory::PermissionDenied,
                            "tool command argument is invalid",
                        ));
                    };
                    parts.push(part.as_str());
                }
                Ok(Some(parts.join(" ")))
            }
            _ => Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool command argument is invalid",
            )),
        };
    }
    Ok(None)
}
/// Redacts secret-suspect object members and recurses into everything else.
pub(super) fn redact_object(args: &Map<String, Value>) -> Map<String, Value> {
    args.iter()
        .map(|(key, value)| {
            if is_secret_key(key) {
                (
                    REDACTED_KEY.to_owned(),
                    Value::String(REDACTED_VALUE.to_owned()),
                )
            } else {
                (key.clone(), redact_value(value))
            }
        })
        .collect()
}
/// Recursively redacts secret-suspect object members inside a value. Arrays
/// carry no key context and recurse element-wise.
pub(super) fn redact_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(redact_object(map)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        other => other.clone(),
    }
}
/// Conservative key-name check; any substring match marks the member
/// secret-bearing.
pub(super) fn is_secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    SECRET_KEY_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
}
/// Rejects text carrying best-effort secret markers. Callers must not treat a
/// pass as proof of secret-freedom.
pub(crate) fn reject_secret_text(text: &str) -> Result<(), AgentError> {
    let lowered = text.to_ascii_lowercase();
    if SECRET_VALUE_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
    {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "tool arguments may contain secret material",
        ));
    }
    Ok(())
}
/// Escapes every control character (including `DEL` and C1 controls that
/// `serde_json` leaves raw) as `\uXXXX`, so returned text never contains raw
/// control bytes.
pub(super) fn escape_controls(text: &str) -> String {
    if !text.chars().any(char::is_control) {
        return text.to_owned();
    }
    use std::fmt::Write as _;
    let mut escaped = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if ch.is_control() {
            let _ = write!(escaped, "\\u{:04x}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }
    escaped
}
/// Returns true only for the M0 automatic read/search/archive tools.
pub(super) fn is_auto_read_tool(name: &str) -> bool {
    AUTO_READ_TOOLS.contains(&name)
}
pub(super) fn validate_archive_arguments(args: &Map<String, Value>) -> Result<String, AgentError> {
    if args
        .keys()
        .any(|key| !matches!(key.as_str(), "output_ref" | "query" | "offset" | "limit"))
    {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "automatic archive arguments are invalid",
        ));
    }
    let Some(Value::String(output_ref)) = args.get("output_ref") else {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "automatic archive arguments are invalid",
        ));
    };
    if output_ref.is_empty()
        || output_ref.len() > 64
        || !output_ref
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "automatic archive arguments are invalid",
        ));
    }
    if let Some(query) = args.get("query") {
        if args.contains_key("offset")
            || args.contains_key("limit")
            || !matches!(query, Value::String(query) if !query.is_empty() && query.len() <= 512 && !query.contains('\0'))
        {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "automatic archive arguments are invalid",
            ));
        }
    } else if args.get("offset").is_some_and(|value| {
        !value
            .as_u64()
            .is_some_and(|offset| offset <= i64::MAX as u64)
    }) || args.get("limit").is_some_and(|value| {
        !value
            .as_u64()
            .is_some_and(|limit| (4..=16384).contains(&limit))
    }) {
        return Err(policy_error(
            ErrorCategory::PermissionDenied,
            "automatic archive arguments are invalid",
        ));
    }
    Ok(output_ref.clone())
}
/// Builds a static, marker-safe policy diagnostic.
pub(super) fn policy_error(category: ErrorCategory, message: &'static str) -> AgentError {
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static safe policy message builds")
}
