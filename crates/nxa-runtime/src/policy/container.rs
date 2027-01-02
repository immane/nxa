use super::*;

impl Policy {
    pub(super) fn validate_container_call(
        &self,
        call: &ToolCall,
        access: ToolAccess,
    ) -> Result<(), AgentError> {
        self.validate()?;
        let expected_revision = if call.tool().name() == "host_exec" {
            M0_REVISION + 2
        } else {
            M0_REVISION
        };
        if call.tool().revision() != expected_revision {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "tool revision does not match the container policy",
            ));
        }
        let expected = match call.tool().name() {
            "host_read" | "host_list" | "host_search" => ToolAccess::Read,
            "host_write" | "host_patch" => ToolAccess::Mutation,
            "host_exec" => ToolAccess::Process,
            _ => {
                return Err(policy_error(
                    ErrorCategory::PermissionDenied,
                    "tool is not registered by the container backend",
                ));
            }
        };
        if access != expected {
            return Err(policy_error(
                ErrorCategory::PermissionDenied,
                "container tool classification is invalid",
            ));
        }
        parse_object_args(call)?;
        Ok(())
    }
    /// Validates the policy boundary: exact [`M0_REVISION`], and only
    /// `host_read`/`host_list`/`host_search`/`host_archive` may be automatic.
    /// An invalid policy fails
    /// closed in [`Self::authorize`] and [`Self::approval_scope`], so a
    /// custom set that names `host_write`/`host_exec` can never widen
    /// automatic execution. Diagnostics are static and never interpolate
    /// tool names or arguments.
    pub fn validate(&self) -> Result<(), AgentError> {
        if self.container {
            if self.revision != M0_REVISION || self.development.is_some() {
                return Err(policy_error(
                    ErrorCategory::InvalidInput,
                    "container policy configuration is invalid",
                ));
            }
            return Ok(());
        }
        if self.revision != M0_REVISION {
            return Err(policy_error(
                ErrorCategory::InvalidInput,
                "policy revision is not the M0 revision",
            ));
        }
        if self.auto_tools.iter().any(|name| !is_auto_read_tool(name)) {
            return Err(policy_error(
                ErrorCategory::InvalidInput,
                "policy auto-approved tool set is invalid",
            ));
        }
        Ok(())
    }
}
