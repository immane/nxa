use super::*;

impl Policy {
    pub fn approval_directory(
        &self,
        call: &ToolCall,
    ) -> Result<Option<std::path::PathBuf>, AgentError> {
        let Some(policy) = &self.development else {
            return Ok(None);
        };
        self.development_target(call)?
            .filter(|path| !policy.is_automatic(path))
            .map_or(Ok(None), |path| Ok(policy.directory(&path).ok()))
    }
    /// Resolves the exact bounded action resource for a call that requires
    /// confirmation:
    /// - `path:<canonical path>` when the arguments carry a logical
    ///   project-relative `path` string;
    /// - `command:<escaped command text>` when they carry a non-empty
    ///   `command` string or `argv` string/string-array;
    /// - `tool:<name>` otherwise and for host command plugins, whose input
    ///   fields do not describe built-in operation scopes.
    ///
    /// This only describes the resource; whether confirmation is required
    /// depends on the policy. The returned scope never authorizes execution by itself,
    /// and no filesystem or symlink claim is made. A command label that
    /// cannot fit the scope bound whole is refused, never truncated: an
    /// approval prompt must not make two different commands look identical.
    pub fn approval_scope(&self, call: &ToolCall) -> Result<ApprovedScope, AgentError> {
        self.validate()?;
        if self.authorizes_exploration(ToolAccess::Read, call.tool()) {
            return bounded_scope("delegate:explore");
        }
        if self.container {
            let access = match call.tool().name() {
                "host_read" | "host_list" | "host_search" => ToolAccess::Read,
                "host_write" | "host_patch" => ToolAccess::Mutation,
                "host_exec" => ToolAccess::Process,
                _ => ToolAccess::Unknown,
            };
            self.validate_container_call(call, access)?;
            return bounded_scope("/workspace");
        }
        if self.is_development() {
            if call.tool().name() == "host_archive" {
                return self.authorize(call);
            }
            #[cfg(feature = "session-tasks-internal")]
            if let Some(scope) = background_scope(call)? {
                self.development_target(call)?;
                return bounded_scope(scope);
            }
            return match self.development_target(call)? {
                Some(path) => {
                    let scope = if call.tool().name() == "host_exec" {
                        nxa_permissions::exec_directory_scope(&path)
                    } else {
                        nxa_permissions::file_scope(&path)
                    }
                    .map_err(|message| policy_error(ErrorCategory::PermissionDenied, message))?;
                    bounded_scope(&scope)
                }
                None if call.tool().name() == "host_exec" => {
                    bounded_scope(nxa_permissions::exec_workspace_scope())
                }
                None => bounded_scope(&format!("tool:{}", call.tool().name())),
            };
        }
        // Command-plugin arguments are tool data, even when their schema
        // happens to name a field `path`, `command`, or `argv`.
        if call.tool().name().starts_with("plugin_") {
            return bounded_scope(&format!("tool:{}", call.tool().name()));
        }
        let args = parse_object_args(call)?;
        if let Some(value) = args.get("path") {
            let Value::String(raw_path) = value else {
                return Err(policy_error(
                    ErrorCategory::PermissionDenied,
                    "tool path argument is invalid",
                ));
            };
            let path = normalize_project_path(raw_path)?;
            return bounded_scope(
                &nxa_permissions::file_scope(std::path::Path::new(&path))
                    .map_err(|message| policy_error(ErrorCategory::PermissionDenied, message))?,
            );
        }
        if let Some(command) = command_argument(&args)? {
            let escaped = escape_controls(&command);
            reject_secret_text(&escaped)?;
            return bounded_scope(&format!("command:{escaped}"));
        }
        bounded_scope(&format!("tool:{}", call.tool().name()))
    }
    /// Builds the complete, bounded, control-escaped, conservatively
    /// redacted preview of the exact immutable arguments for an approval
    /// notice: the tool name followed by a compact JSON object.
    ///
    /// Values under secret-suspect keys are replaced with `[redacted]` (and
    /// the key name with `[redacted-key]`); any remaining value matching the
    /// best-effort secret marker net is rejected instead of displayed. If
    /// the complete preview cannot fit [`MAX_SUMMARY_BYTES`] it is refused
    /// with a static diagnostic, never truncated. Redaction and the marker
    /// net are best-effort only: callers must pre-redact at the source, and
    /// a returned preview is not a secret-free guarantee. A preview never
    /// authorizes execution.
    pub fn approval_preview(&self, call: &ToolCall) -> Result<String, AgentError> {
        self.validate()?;
        let args = parse_object_args(call)?;
        let json = serde_json::to_string(&Value::Object(redact_object(&args))).map_err(|_| {
            policy_error(
                ErrorCategory::Internal,
                "tool arguments could not be rendered",
            )
        })?;
        let escaped = escape_controls(&json);
        reject_secret_text(&escaped)?;
        let name = call.tool().name();
        #[cfg(feature = "session-tasks-internal")]
        let name = if name == "host_exec" && args.get("background") == Some(&Value::Bool(true)) {
            match args.get("delivery").and_then(Value::as_str) {
                Some("queue") => {
                    "host_exec (background: may continue after this run and start one new read-only model turn with usage charges)"
                }
                Some("steer") => {
                    "host_exec (background: may continue after this run; notify only this run)"
                }
                _ => "host_exec (background: may continue after this run)",
            }
        } else {
            name
        };
        let preview = format!("{name} {escaped}");
        if preview.len() > MAX_SUMMARY_BYTES {
            return Err(policy_error(
                ErrorCategory::ResourceLimit,
                "approval preview exceeds its bound",
            ));
        }
        Ok(preview)
    }
    pub(crate) fn tool_started_preview(&self, call: &ToolCall) -> Result<String, AgentError> {
        match self.approval_preview(call) {
            Err(error)
                if error.category() == ErrorCategory::ResourceLimit
                    && call.tool().name() == "delegate_start" => {}
            result => return result,
        }
        // A display-only summary, never used as the exact approval preview.
        // The full argument preview already passed the secret check above.
        let args = parse_object_args(call)?;
        let role_text = args
            .get("role")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase);
        let role = match role_text.as_deref() {
            Some("explore") => "explore",
            Some("propose") => "propose",
            Some("edit") => "edit",
            _ => "",
        };
        let task = args
            .get("task")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let end = task.floor_char_boundary(task.len().min(120));
        let suffix = if end < task.len() { "…" } else { "" };
        let json = serde_json::json!({
            "role": role, "task": format!("{}{suffix}", &task[..end]), "task_preview": true,
        });
        let escaped = escape_controls(&json.to_string());
        reject_secret_text(&escaped)?;
        Ok(format!("delegate_start {escaped}"))
    }
    /// Returns true when the registered tool requires an approval grant before
    /// dispatch, from its host-registration `access` category.
    ///
    /// Under the strict policy, every non-read category requires approval.
    /// Explicit host-built policies may allow specific scoped tools.
    /// A [`ToolAccess::Read`] tool requires approval unless the host
    /// allowlist names it; even then, [`Self::authorize`] still refuses
    /// automatic execution unless the arguments resolve to a valid resource
    /// scope. This is the admission-time classification only; it is not the
    /// authorization boundary.
    #[must_use]
    pub fn requires_approval(&self, access: ToolAccess, tool: &ToolId) -> bool {
        if self.is_unrestricted()
            && tool.revision() == self.revision
            && matches!(
                (tool.name(), access),
                ("host_write" | "host_patch", ToolAccess::Mutation)
                    | ("host_exec", ToolAccess::Process)
            )
        {
            return false;
        }
        if (self.authorizes_exploration(access, tool)
            || self.authorizes_helper_patch(access, tool)
            || self.authorizes_project_create(access, tool)
            || self.authorizes_workspace_command(access, tool))
            && self.validate().is_ok()
        {
            return false;
        }
        access != ToolAccess::Read || !self.auto_tools.iter().any(|name| name == tool.name())
    }
}

#[cfg(feature = "session-tasks-internal")]
pub(super) fn background_scope(call: &ToolCall) -> Result<Option<&'static str>, AgentError> {
    if call.tool().name() != "host_exec" {
        return Ok(None);
    }
    let args = parse_object_args(call)?;
    let invalid = || {
        policy_error(
            ErrorCategory::PermissionDenied,
            "invalid background command scope or delivery",
        )
    };
    if args.get("background") != Some(&Value::Bool(true)) {
        return if args.contains_key("delivery") {
            Err(invalid())
        } else {
            Ok(None)
        };
    }
    if args.contains_key("write_dir") {
        return Err(invalid());
    }
    match args.get("delivery") {
        None => Ok(Some("exec:background")),
        Some(value) if value == "queue" => Ok(Some("exec:background:queue")),
        Some(value) if value == "steer" => Ok(Some("exec:background:steer")),
        _ => Err(invalid()),
    }
}
