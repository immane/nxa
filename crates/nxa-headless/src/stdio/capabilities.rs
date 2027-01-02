use super::*;

pub(super) fn skills_unavailable(id: &str) -> Value {
    rejected(
        id,
        ErrorCategory::StorageFailure,
        "skills-unavailable",
        "skills could not be read",
    )
}
/// Reports the child's shared runtime diagnostics sink state. A sink that
/// could not be opened at startup stays failed for the whole process.
pub(super) fn diagnostics_status(shared: &Arc<Shared>, id: &str) -> Value {
    let write_failed = shared.diagnostics_failed
        || shared
            .diagnostics
            .as_ref()
            .is_some_and(nxa_session::diagnostics::DiagnosticLog::write_failed);
    reply(
        id,
        CommandReply::Accepted,
        None,
        Some(json!({ "write_failed": write_failed })),
    )
}
