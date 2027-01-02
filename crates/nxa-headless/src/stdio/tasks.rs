use super::*;

pub(super) fn task_views_unavailable(id: &str) -> Value {
    rejected(
        id,
        ErrorCategory::UnsupportedCapability,
        TASK_VIEWS_UNAVAILABLE_CODE,
        TASK_VIEWS_UNAVAILABLE_MESSAGE,
    )
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
pub(super) fn task_request_invalid(id: &str, message: &'static str) -> Value {
    rejected(
        id,
        ErrorCategory::InvalidInput,
        "invalid-task-request",
        message,
    )
}
/// Only a new local development workspace session in an internal macOS/Linux
/// build may explicitly negotiate task views. Scripted, strict, container,
/// restored and older-peer sessions never acquire them.
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
pub(super) fn task_views_eligible(shared: &Shared) -> bool {
    #[cfg(any(test, feature = "testing"))]
    if shared.scripted_provider {
        return false;
    }
    !shared.strict_tools
        && shared.permission_mode == Some(PermissionMode::Development)
        && shared.execution == ExecutionMode::Local
        && shared
            .tools_root
            .as_deref()
            .is_some_and(|root| root.is_dir())
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
pub(super) fn task_id_is_valid(task_id: &str) -> bool {
    !task_id.is_empty()
        && task_id.len() <= MAX_TASK_ID_BYTES
        && !task_id.chars().any(char::is_control)
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
pub(super) fn validate_task_request(
    action: &str,
    task_id: Option<&str>,
    stream: Option<&str>,
    offset: u64,
) -> Result<(), &'static str> {
    match action {
        "list" => {
            if task_id.is_some() || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "stop" => {
            if !task_id.is_some_and(task_id_is_valid) || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "output" => {
            if !task_id.is_some_and(task_id_is_valid) {
                return Err("invalid task arguments");
            }
            if !matches!(stream, None | Some("stdout" | "stderr")) {
                return Err("invalid task arguments");
            }
        }
        _ => return Err("invalid task action"),
    }
    Ok(())
}
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
pub(super) fn task_inspect_error(id: &str, message: &'static str) -> Value {
    match message {
        "unknown or expired task" => stale_reply(id, "task is unknown"),
        "invalid task action"
        | "invalid task arguments"
        | "missing task id"
        | "unexpected argument for task action"
        | "invalid stream"
        | "cursor beyond stream" => task_request_invalid(id, message),
        message if message == TASK_VIEWS_UNAVAILABLE_MESSAGE => task_views_unavailable(id),
        "session closed" | "inactive task scope" => task_views_unavailable(id),
        _ => rejected(
            id,
            ErrorCategory::Internal,
            "task-inspect-failed",
            "task inspection failed",
        ),
    }
}
/// Completes an `@path` prefix beneath the child's canonical workspace root.
pub(super) fn project_complete(
    shared: &Arc<Shared>,
    id: &str,
    prefix: &str,
    limit: usize,
) -> Value {
    let completion = match shared.workspace_root.as_deref() {
        Some(root) => {
            nxa_tools::project_complete::complete_project_paths(Path::new(root), prefix, limit)
        }
        None => nxa_tools::project_complete::ProjectCompletion::default(),
    };
    let completion = nxa_wire::ProjectCompletion {
        paths: completion.paths,
        truncated: completion.truncated,
    };
    reply(
        id,
        CommandReply::Accepted,
        None,
        Some(nxa_wire::encode_project_completion(&completion)),
    )
}
