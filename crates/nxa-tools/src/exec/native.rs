//! Explicit operator-selected execution. The launcher owns isolation.
use super::*;
use std::os::unix::process::CommandExt;

#[cfg(test)]
mod tests;

pub struct NativeExecutor {
    policy: nxa_permissions::UnrestrictedFilePolicy,
    excluded_env: Option<String>,
}

impl NativeExecutor {
    pub fn new(root: &Path) -> Result<Self, nxa_core::AgentError> {
        let policy = nxa_permissions::UnrestrictedFilePolicy::new(root)
            .map_err(|message| error(ErrorCategory::InvalidInput, message))?;
        Ok(Self {
            policy,
            excluded_env: None,
        })
    }

    /// Keep a launcher-owned credential out of the inherited environment.
    #[must_use]
    pub fn without_env(mut self, name: &str) -> Self {
        self.excluded_env = Some(name.to_owned());
        self
    }

    fn run(&self, call: &ToolCall, context: &ToolContext) -> Result<(String, bool), Failure> {
        check_active(context)?;
        let args: serde_json::Value =
            serde_json::from_str(call.args().as_str()).map_err(|_| Failure::Invalid)?;
        let object = args.as_object().ok_or(Failure::Invalid)?;
        if object.keys().any(|k| !matches!(k.as_str(), "argv" | "cwd")) {
            return Err(Failure::Invalid);
        }
        let raw = match object.get("cwd") {
            Some(value) => value.as_str().ok_or(Failure::Invalid)?,
            None => ".",
        };
        let cwd = self.policy.resolve(raw).map_err(|_| Failure::Permission)?;
        if !cwd.is_dir()
            || !nxa_permissions::exec_directory_scope_matches(context.scope().as_str(), &cwd)
        {
            return Err(Failure::Permission);
        }
        let mut argv = args["argv"].as_array().ok_or(Failure::Invalid)?.iter();
        let program = argv
            .next()
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty() && !s.contains('\0'))
            .ok_or(Failure::Invalid)?;
        let mut command = Command::new(program);
        if let Some(name) = &self.excluded_env {
            command.env_remove(name);
        }
        for arg in argv {
            command.arg(
                arg.as_str()
                    .filter(|s| !s.contains('\0'))
                    .ok_or(Failure::Invalid)?,
            );
        }
        command.current_dir(cwd).process_group(0);
        SandboxedExecutor::run_prepared(command, None, context, None)
    }
}

impl ToolPort for NativeExecutor {
    fn describe(&self) -> ToolSpec {
        ToolSpec::new(
            ToolId::new(HOST_EXEC_TOOL, M0_REVISION).expect("static id"),
            "Run argv directly as the OS user with inherited environment and networking. Optional cwd defaults to the workspace. No sandbox.",
            r#"{"type":"object","properties":{"argv":{"type":"array","items":{"type":"string"},"minItems":1},"cwd":{"type":"string","minLength":1}},"required":["argv"],"additionalProperties":false}"#,
        ).expect("native command specification")
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        SandboxedExecutor::outcome(self.run(call, context), context)
    }
}
