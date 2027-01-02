use super::*;

impl Policy {
    pub(super) fn native_scope(
        &self,
        call: &ToolCall,
        access: ToolAccess,
    ) -> Result<ApprovedScope, AgentError> {
        let denied = || {
            policy_error(
                ErrorCategory::PermissionDenied,
                "native tool scope is unavailable",
            )
        };
        let policy = self.native.as_ref().ok_or_else(denied)?;
        if call.tool().revision() != self.revision {
            return Err(denied());
        }
        let args = parse_object_args(call)?;
        let scope = match (call.tool().name(), access) {
            ("host_read" | "host_list" | "host_search", ToolAccess::Read)
            | ("host_write" | "host_patch", ToolAccess::Mutation) => policy.scope(
                args.get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(denied)?,
            ),
            ("host_exec", ToolAccess::Process) => {
                let raw = match args.get("cwd") {
                    Some(value) => value.as_str().ok_or_else(denied)?,
                    None => ".",
                };
                let dir = policy.resolve(raw).map_err(|_| denied())?;
                if !dir.is_dir() {
                    return Err(denied());
                }
                nxa_permissions::exec_directory_scope(&dir)
            }
            _ => return Err(denied()),
        }
        .map_err(|_| denied())?;
        bounded_scope(&scope)
    }
    pub(super) fn authorizes_project_create(&self, access: ToolAccess, tool: &ToolId) -> bool {
        self.windows_workspace
            && access == ToolAccess::Mutation
            && tool.revision() == self.revision
            && tool.name() == "host_write"
    }
    pub(super) fn authorizes_workspace_command(&self, access: ToolAccess, tool: &ToolId) -> bool {
        self.windows_workspace
            && access == ToolAccess::Process
            && tool.revision() == self.revision
            && tool.name() == "host_exec"
    }
    pub(crate) fn development_root(&self) -> Option<&std::path::Path> {
        self.development
            .as_ref()
            .map(nxa_permissions::DirectoryPolicy::root)
    }
    pub(super) fn authorizes_helper_patch(&self, access: ToolAccess, tool: &ToolId) -> bool {
        self.helper_patch
            && access == ToolAccess::Mutation
            && tool.revision() == self.revision
            && tool.name() == "host_patch"
    }
    pub(super) fn authorizes_exploration(&self, access: ToolAccess, tool: &ToolId) -> bool {
        self.exploration
            && tool.revision() == self.revision
            && access == ToolAccess::Read
            && matches!(tool.name(), "delegate_start" | "delegate_await")
    }
    /// Whether a host registration revision is allowed by this policy.
    /// Container `host_exec` has a distinct argument contract and therefore
    /// deliberately uses its own revision; all other registrations remain on
    /// the M0 revision.
    pub fn accepts_tool_revision(&self, name: &str, revision: u32) -> bool {
        if self.container && name == "host_exec" {
            revision == M0_REVISION + 2
        } else {
            revision == self.revision
        }
    }
    pub fn authorize_with_directories(
        &self,
        call: &ToolCall,
        directories: &[std::path::PathBuf],
        access: ToolAccess,
    ) -> Result<ApprovedScope, AgentError> {
        if self.authorizes_helper_patch(access, call.tool()) {
            self.validate()?;
            return bounded_scope(nxa_permissions::HELPER_PATCH_SCOPE);
        }
        if self.authorizes_workspace_command(access, call.tool()) {
            self.validate()?;
            let args = parse_object_args(call)?;
            if args.len() != 1
                || !args
                    .get("argv")
                    .and_then(Value::as_array)
                    .is_some_and(|argv| argv.len() == 6 && argv.iter().all(Value::is_string))
            {
                return Err(policy_error(
                    ErrorCategory::PermissionDenied,
                    "Windows workspace commands require fixed PowerShell argv",
                ));
            }
            // Bind the very same command scope as a strict call. The MXC
            // port still verifies its exact image, flags and launch policy.
            return self.approval_scope(call);
        }
        if self.authorizes_project_create(access, call.tool()) {
            self.validate()?;
            let args = parse_object_args(call)?;
            let raw = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| *path != ".")
                .ok_or_else(invalid_project_creation)?;
            if args.len() != 2 || !args.get("content").is_some_and(Value::is_string) {
                return Err(invalid_project_creation());
            }
            let path = normalize_project_path(raw)?;
            return bounded_scope(
                &nxa_permissions::file_scope(std::path::Path::new(&path))
                    .map_err(|_| invalid_project_creation())?,
            );
        }
        if self.authorizes_exploration(access, call.tool()) {
            self.validate()?;
            return bounded_scope("delegate:explore");
        }
        if self.container {
            self.validate_container_call(call, access)?;
            return bounded_scope("/workspace");
        }
        if self.is_unrestricted() && call.tool().name() != "host_archive" {
            return self.native_scope(call, access);
        }
        if !self.is_development() {
            return self.authorize(call);
        }
        if self.call_requires_approval(call, directories, access)? {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool call needs approval",
            ));
        }
        self.approval_scope(call)
    }
    pub(super) fn development_target(
        &self,
        call: &ToolCall,
    ) -> Result<Option<std::path::PathBuf>, AgentError> {
        self.validate()?;
        if call.tool().revision() != self.revision {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool revision does not match the policy revision",
            ));
        }
        let policy = self.development.as_ref().ok_or_else(|| {
            policy_error(ErrorCategory::Internal, "development policy is unavailable")
        })?;
        let args = parse_object_args(call)?;
        let value = match call.tool().name() {
            "host_read" | "host_list" | "host_search" | "host_write" | "host_patch" => {
                args.get("path")
            }
            "host_exec" => {
                let Some(value) = args.get("write_dir") else {
                    return Ok(None);
                };
                Some(value)
            }
            _ => return Ok(None),
        };
        let path = value.and_then(Value::as_str).ok_or_else(|| {
            policy_error(
                ErrorCategory::PermissionDenied,
                "tool path argument is invalid",
            )
        })?;
        let target = policy
            .resolve(path)
            .map_err(|message| policy_error(ErrorCategory::PermissionDenied, message))?;
        if call.tool().name() == "host_exec" && !target.is_dir() {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "exec write directory must exist",
            ));
        }
        Ok(Some(target))
    }
    /// Authorizes one automatic scoped read/search and returns its exact
    /// approved resource scope.
    ///
    /// Fail-closed sequence:
    /// 1. the policy itself must validate (exact M0 revision, only the
    ///    scoped reads/search and `host_archive` automatic);
    /// 2. the call's tool revision must equal the policy revision;
    /// 3. the tool must be automatic;
    /// 4. arguments must pass the strict JSON parse (duplicate keys and
    ///    depth/node/byte budgets rejected). Path tools require a canonical
    ///    logical project-relative path; reads also allow bounded integer
    ///    byte-page `offset` and `limit`; searches require a nonempty `query`;
    ///    archive retrieval requires a bounded call reference and optional
    ///    query or byte range.
    ///
    /// A refusal returns a static diagnostic and never interpolates the
    /// rejected arguments. The returned scope is `read:<path>`,
    /// `search:<path>`, or `archive:<call>`. No filesystem or symlink claim
    /// is made.
    pub fn authorize(&self, call: &ToolCall) -> Result<ApprovedScope, AgentError> {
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
        self.validate()?;
        if call.tool().revision() != self.revision {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool revision does not match the policy revision",
            ));
        }
        let name = call.tool().name();
        if self.requires_approval(ToolAccess::Read, call.tool()) || !is_auto_read_tool(name) {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool is not authorized for automatic execution",
            ));
        }
        let args = parse_object_args(call)?;
        if name == "host_archive" {
            let output_ref = validate_archive_arguments(&args)?;
            return bounded_scope(&format!("archive:{output_ref}"));
        }
        let valid_args = if name == "host_read" {
            args.keys()
                .all(|key| matches!(key.as_str(), "path" | "offset" | "limit"))
                && args.get("offset").is_none_or(|value| {
                    value
                        .as_u64()
                        .is_some_and(|offset| offset <= i64::MAX as u64)
                })
                && args.get("limit").is_none_or(|value| {
                    value
                        .as_u64()
                        .is_some_and(|limit| (4..=16384).contains(&limit))
                })
        } else {
            args.len() == if name == "host_search" { 2 } else { 1 }
        };
        if !valid_args {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "automatic tool arguments are not a canonical path",
            ));
        }
        let Some(Value::String(raw_path)) = args.get("path") else {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "automatic tool arguments are not a canonical path",
            ));
        };
        if raw_path == "." && name == "host_read" {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool path contains a parent traversal",
            ));
        }
        let path = normalize_project_path(raw_path)?;
        if name == "host_search"
            && !matches!(args.get("query"), Some(Value::String(query)) if !query.is_empty())
        {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "automatic tool arguments are not a canonical path",
            ));
        }
        let prefix = match name {
            "host_search" => "search:",
            "host_list" => "list:",
            _ => "read:",
        };
        bounded_scope(&format!("{prefix}{path}"))
    }
}
