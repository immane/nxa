use super::*;

impl Frontend {
    /// Replaces the header workspace with the backend-reported root. A child
    /// that reports no root must not keep the TUI process directory.
    pub(super) fn apply_workspace_root(&mut self, root: Option<&str>) {
        match root {
            Some(root) => self.state.set_project_dir(root),
            None => self.state.clear_project_dir(),
        }
    }
}

/// Applies a child-reported workspace to the header. Older children omit it
/// and keep the TUI process directory.
pub(super) fn apply_backend_workspace(front: &mut Frontend, backend: &InProcessBackend) {
    if let Some(root) = backend.reported_workspace_root() {
        front.apply_workspace_root(root.as_deref());
    }
}
/// Mirrors every capability this child advertises onto one frontend. Older
/// children keep the local Skills, completion, configuration and restore
/// behavior because the corresponding client stays `None`.
pub(super) fn attach_backend_capabilities(front: &mut Frontend, backend: &InProcessBackend) {
    front.backend_is_stdio = backend.is_stdio();
    front.stdio_submit_model = backend.supports_submit_model();
    front.stdio_config = backend.config_client();
    front.stdio_skills = backend.skills_catalog_client();
    front.stdio_path_completion = backend.project_complete_client();
    front.execution_report = backend.reported_execution_report();
    apply_backend_workspace(front, backend);
}
