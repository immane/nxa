//! Transport-neutral provider selection state.
//!
//! Slots keep their selected model and frozen run binding here. The actual
//! provider resolution and run dispatch belong to the backend implementation;
//! the client only mirrors what the header shows and freezes a selection
//! before dispatch.

use std::sync::{Arc, Mutex};

use nxa_config::UserConfig;
use nxa_core::RunId;

use crate::config::{ExecutionMode, SessionConfig};

/// Provider selection for one slot, shared by its frontend and its runtime.
/// Cloned into the provider at slot creation and refreshed on every model
/// switch, so cycling models applies to the next run without a restart. The
/// credential itself is never stored here: it is resolved from the document's
/// adjacent credentials file (or its environment reference) when the run first
/// needs it.
#[derive(Debug, Clone)]
pub struct LiveSelection {
    pub config: UserConfig,
    /// Path the document was loaded from; its directory holds the stored
    /// credentials file. `None` means no path-based configuration exists.
    pub config_path: Option<std::path::PathBuf>,
    pub provider_settings: nxa_config::settings::ProviderSettings,
    pub active_model: Option<String>,
    /// Scripted demo explicitly requested by an offline test fixture.
    #[cfg(any(test, feature = "testing"))]
    pub demo: bool,
    /// Selection captured immediately before submit and consumed by the
    /// provider when this accepted run first invokes it.
    pub pending_run: Option<Box<LiveSelection>>,
    pub pending_run_id: Option<RunId>,
}

/// Shared handle between a slot's [`RunSelection`] and its provider.
pub type LiveHandle = Arc<Mutex<LiveSelection>>;

impl LiveSelection {
    /// Snapshot the same startup selection for both local and stdio backends.
    #[must_use]
    #[inline]
    pub fn from_session(session: &SessionConfig) -> Self {
        let (config, config_path) = {
            let document = session
                .user_config
                .lock()
                .expect("user configuration lockable");
            (document.config.clone(), document.path.clone())
        };
        Self {
            config,
            config_path,
            provider_settings: session.settings.provider().clone(),
            active_model: session.active_model.clone(),
            #[cfg(any(test, feature = "testing"))]
            demo: session.demo,
            pending_run: None,
            pending_run_id: None,
        }
    }
}

/// Frontend-facing wrapper over the shared provider selection. It exposes
/// only the operations the presentation layer performs; the mutex and the
/// runtime stay private to the backend implementation.
#[derive(Clone)]
pub struct RunSelection {
    binding: LiveHandle,
}

impl RunSelection {
    #[must_use]
    pub fn from_handle(binding: LiveHandle) -> Self {
        Self { binding }
    }

    /// Demo-only selection over an empty configuration.
    #[must_use]
    #[cfg(any(test, feature = "testing"))]
    pub fn demo() -> Self {
        Self::from_handle(Arc::new(Mutex::new(LiveSelection {
            config: UserConfig::default_config(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: None,
            demo: true,
            pending_run: None,
            pending_run_id: None,
        })))
    }

    /// Mirrors the current document and selection into the runtime's shared
    /// selection, so the next run resolves what the header shows.
    pub fn sync(&self, config: UserConfig, active_model: Option<String>) {
        let mut binding = self.binding.lock().expect("live selection lockable");
        binding.config = config;
        binding.active_model = active_model;
    }

    /// Freezes the current provider/model choice before dispatch. The
    /// provider consumes this snapshot on its first call for the run.
    pub fn prepare_run(&self) -> bool {
        let mut binding = self.binding.lock().expect("live selection lockable");
        // A pending snapshot belongs to a previously accepted run whose
        // provider has not made its first call yet. A Busy submission
        // must never replace that run's execution identity.
        if binding.pending_run.is_some() {
            return false;
        }
        let mut snapshot = binding.clone();
        snapshot.pending_run = None;
        snapshot.pending_run_id = None;
        binding.pending_run = Some(Box::new(snapshot));
        binding.pending_run_id = None;
        true
    }

    pub fn clear_unaccepted(&self, owns_pending: bool) {
        if owns_pending {
            let mut binding = self.binding.lock().expect("live selection lockable");
            binding.pending_run = None;
            binding.pending_run_id = None;
        }
    }

    pub fn bind_pending(&self, run: &RunId) {
        let mut binding = self.binding.lock().expect("live selection lockable");
        if binding.pending_run.is_some() {
            binding.pending_run_id = Some(run.clone());
        }
    }

    pub fn clear_unconsumed(&self, run: &RunId) {
        let mut binding = self.binding.lock().expect("live selection lockable");
        if binding.pending_run_id.as_ref() == Some(run) {
            binding.pending_run = None;
            binding.pending_run_id = None;
        }
    }

    #[must_use]
    pub fn pending_run_id(&self) -> Option<RunId> {
        self.binding
            .lock()
            .expect("live selection lockable")
            .pending_run_id
            .clone()
    }

    /// Reads the model identity frozen by [`Self::prepare_run`] without
    /// consuming it. This is the value a stdio submit sends to the child so
    /// the run is bound to the model selected when it was accepted.
    #[must_use]
    pub fn frozen_model(&self) -> Option<String> {
        let binding = self.binding.lock().expect("live selection lockable");
        binding
            .pending_run
            .as_deref()
            .unwrap_or(&binding)
            .active_model
            .clone()
    }

    #[must_use]
    pub fn provider_notice(&self) -> String {
        provider_notice(&self.binding.lock().expect("live selection lockable"))
    }

    #[must_use]
    pub fn wiring_notice(
        &self,
        tools_root: Option<&std::path::Path>,
        execution: ExecutionMode,
    ) -> String {
        let selection = self.binding.lock().expect("live selection lockable");
        wiring_notice(&selection, tools_root, execution)
    }
}

/// Takes the frozen selection for `run`, or the current selection when no run
/// snapshot was captured.
#[must_use]
pub fn take_selection_for_run(binding: &LiveHandle, run: &RunId) -> LiveSelection {
    let mut binding = binding.lock().expect("live selection lockable");
    if binding
        .pending_run_id
        .as_ref()
        .is_some_and(|pending| pending != run)
    {
        binding.pending_run = None;
        binding.pending_run_id = None;
    }
    let selection = binding
        .pending_run
        .take()
        .map_or_else(|| binding.clone(), |snapshot| *snapshot);
    binding.pending_run_id = None;
    selection
}

fn provider_notice(selection: &LiveSelection) -> String {
    match selection.active_model.as_deref() {
        Some(model) => format!("selected model ({model}); provider validated on submission"),
        #[cfg(any(test, feature = "testing"))]
        None if selection.demo => "demo script".to_owned(),
        None => "no model selected".to_owned(),
    }
}

/// Reports the selection without resolving credentials or claiming it is usable.
#[must_use]
pub fn wiring_notice(
    selection: &LiveSelection,
    tools_root: Option<&std::path::Path>,
    execution: ExecutionMode,
) -> String {
    let provider = provider_notice(selection);
    let tools = match (execution, tools_root) {
        (ExecutionMode::Container, Some(root)) => format!(
            "UNVALIDATED container tools at {} (workspace is writable; isolation is not established)",
            root.display()
        ),
        (ExecutionMode::Container, None) => {
            "UNVALIDATED container tools (workspace unavailable)".to_owned()
        }
        (ExecutionMode::Local, None) => "tools unavailable (workspace unavailable)".to_owned(),
        (ExecutionMode::Local, Some(root)) => format!(
            "real file tools + exec at {} (approval and sandbox policy depends on permission mode)",
            root.display()
        ),
    };
    format!("wiring: {provider}; {tools}")
}
