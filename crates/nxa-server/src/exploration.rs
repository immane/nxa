//! Thin host adapter over the shared delegation controls.
//!
//! The Server owns the per-run parent model binding and the configuration /
//! credential inputs used to resolve child providers. Role parsing, delivery,
//! proposal verification, edit admission and receipt encoding live in
//! `nxa_bootstrap::delegation`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(super) use nxa_bootstrap::delegation::edits_json;
use nxa_bootstrap::delegation::{ChildModels, Controls as SharedControls};
use nxa_config::{
    ModelEntry, ProviderProfile, ProviderSettings, ToolsSettings, UserConfig, resolve_credential_at,
};
use nxa_core::{AgentError, ProviderPort, RequestId, RunId, ToolRegistration, ToolSpec};
use nxa_runtime::{ExplorationHandoff, Runtime};
use nxa_tools::{EditProject, MutationOwnership};

/// Host-side adapter around the shared delegation controller.
pub(super) struct Controls {
    shared: Arc<SharedControls>,
    pub(super) models: Arc<HostModels>,
}

pub(super) struct HostModels {
    config: Arc<Mutex<UserConfig>>,
    allowed_models: Vec<String>,
    provider_settings: ProviderSettings,
    credentials: Option<PathBuf>,
    pub(super) parent: Mutex<Option<ParentModel>>,
}

pub(super) struct ParentModel {
    pub(super) run: RunId,
    pub(super) binding: Option<(ProviderProfile, ModelEntry)>,
    pub(super) supports_child_completion: bool,
    pub(super) allows_helper_edits: bool,
}

impl Controls {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        handle: tokio::runtime::Handle,
        config: Arc<Mutex<UserConfig>>,
        allowed_models: Vec<String>,
        provider_settings: ProviderSettings,
        credentials: Option<PathBuf>,
        root: &Path,
        settings: &ToolsSettings,
        supports_child_completion: bool,
        ownership: Option<MutationOwnership>,
    ) -> Result<Arc<Self>, AgentError> {
        let reads = nxa_tools::project_read_tools(root, settings)?;
        let edit_project = ownership.and_then(|ownership| EditProject::bind(root, ownership).ok());
        let models = Arc::new(HostModels {
            config,
            allowed_models,
            provider_settings,
            credentials,
            parent: Mutex::new(None),
        });
        let shared = SharedControls::with_host(
            handle,
            reads,
            models.clone(),
            supports_child_completion,
            edit_project,
        );
        Ok(Arc::new(Self { shared, models }))
    }

    pub(super) fn bind(&self, runtime: &Runtime) {
        self.shared.bind(runtime);
    }

    pub(super) fn bind_handoff(
        &self,
        handler: impl Fn(RunId, RequestId, ExplorationHandoff) + Send + Sync + 'static,
    ) {
        self.shared.bind_handoff(handler);
    }

    pub(super) const REGISTRATION_COUNT: usize = SharedControls::REGISTRATION_COUNT;

    pub(super) fn can_edit(&self) -> bool {
        self.shared.can_edit()
    }

    pub(super) fn edit_schema(&self) -> Option<ToolSpec> {
        self.shared.edit_schema()
    }

    pub(super) fn registrations(self: &Arc<Self>) -> [ToolRegistration; Self::REGISTRATION_COUNT] {
        self.shared.registrations()
    }
}

impl ChildModels for HostModels {
    fn grants(&self, run: &RunId) -> Result<(bool, bool), &'static str> {
        let slot = self.parent.lock().expect("parent model lockable");
        let parent = slot
            .as_ref()
            .filter(|model| &model.run == run)
            .ok_or("exploration parent model is unavailable")?;
        Ok((parent.supports_child_completion, parent.allows_helper_edits))
    }

    fn child_provider(
        &self,
        parent: &RunId,
        requested: Option<&str>,
        thinking: &str,
    ) -> Result<Arc<dyn ProviderPort + Send + Sync>, &'static str> {
        let binding = {
            let parent_lock = self.parent.lock().expect("parent model lockable");
            let parent = parent_lock
                .as_ref()
                .filter(|model| &model.run == parent)
                .ok_or("exploration parent model is unavailable")?;
            parent.binding.clone()
        };
        let (adapter, credential) = nxa_bootstrap::session::prepare_child_provider(
            &self.config.lock().expect("config lockable"),
            binding.as_ref().map(|(p, m)| (p, m)),
            &self.allowed_models,
            requested,
            thinking,
            &self.provider_settings,
        )?;
        let credential = resolve_credential_at(&credential, self.credentials.as_deref())
            .map_err(|_| "exploration provider credential is unavailable")?;
        Ok(Arc::new(adapter.with_resolved_credential(credential)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_config::{ProviderSettings, ToolsSettings, UserConfig};
    use nxa_tools::MutationOwnership;

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn helper_descriptions_list_only_authorized_roles() {
        let root =
            std::env::temp_dir().join(format!("nxa-exploration-roles-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(root.clone());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let controls = Controls::new(
            runtime.handle().clone(),
            Arc::new(Mutex::new(UserConfig::default_config())),
            Vec::new(),
            ProviderSettings::default(),
            None,
            &root,
            &ToolsSettings::default(),
            false,
            Some(MutationOwnership::default()),
        )
        .unwrap();
        let read_only = controls.registrations()[0].port().describe();
        assert!(
            read_only
                .description()
                .contains("Role must be explore or propose (case-insensitive).")
        );
        assert!(
            !read_only
                .description()
                .contains("explore, propose, or edit")
        );
        let edit = controls.edit_schema().expect("edit schema is available");
        assert!(
            edit.description()
                .contains("Role must be explore, propose, or edit (case-insensitive).")
        );
        assert!(
            !edit
                .description()
                .contains("Role must be explore or propose")
        );
        assert!(edit.description().contains("use role edit with files"));
    }
}
