use super::*;

impl Frontend {
    pub(super) fn new(session: SessionId) -> Self {
        Self {
            state: AppState::new(),
            prompts: prompts::Prompts::default(),
            #[cfg(feature = "session-tasks-internal")]
            tasks: tasks::View::default(),
            focus: Focus::Composer,
            session,
            merger: EventMerger::new(),
            checked_run: None,
            snapshot_completeness: SnapshotCompleteness::Unknown,
            terminal_outcome: None,
            incomplete_run_seen: false,
            close_warning: None,
            request_counter: 0,
            live_approval: None,
            reported_gaps: 0,
            rejected_reported: false,
            state_rejected: 0,
            state_rejected_reported: false,
            user_config: shared_user_config(UserConfig::default_config(), None),
            active_model: None,
            run_models: HashMap::new(),
            selection: None,
            execution: ExecutionMode::Local,
            execution_report: None,
            backend_is_stdio: false,
            stdio_submit_model: false,
            stdio_config: None,
            stdio_skills: None,
            stdio_path_completion: None,
            completion_generation: 0,
            pending_completion: None,
            stdio_model_notice_shown: false,
            #[cfg(not(feature = "in-process"))]
            completion_unavailable_noticed: false,
            pending_session_cmds: Vec::new(),
            catalog: None,
            connect: None,
            free_alternatives: Vec::new(),
            draft_skill: None,
            storage_busy: false,
            pointer_press: None,
            g_pending: false,
            clipboard_writer: yank_to_clipboard,
            tool_network_access: true,
        }
    }
    /// Builds a frontend over the already-loaded startup configuration, so
    /// the interactive and headless paths share one load and one document.
    pub(super) fn with_config(session: SessionId, config: SessionConfig) -> Self {
        let execution_report = Some(backend::session_execution_report(&config));
        let mut front = Self {
            user_config: config.user_config,
            active_model: config.active_model,
            run_models: HashMap::new(),
            tool_network_access: config.settings.tools().network_access,
            execution_report,
            ..Self::new(session)
        };
        front
            .state
            .set_settings(config.settings.tui().clone())
            .expect("validated startup preferences");
        let show_reasoning = front.config_snapshot().show_reasoning();
        front.state.set_reasoning_visible(show_reasoning);
        front.sync_model_display();
        // Composer modes: built-ins first, then configuration customs, with
        // the configured default (or `build`) selected.
        let mut modes = vec![AgentMode::plan(), AgentMode::build()];
        let user_config = front.config_snapshot();
        modes.extend(user_config.modes().iter().cloned());
        front.state.set_modes(modes, user_config.default_mode());
        if let Some(dir) = session_project_dir() {
            front.state.set_project_dir(dir);
        }
        front
    }
    pub(super) fn config_snapshot(&self) -> UserConfig {
        user_config_snapshot(&self.user_config)
    }
    /// Replaces the presentation document with the child's safe snapshot.
    /// `boot` also re-derives the startup model, which is only correct when
    /// the snapshot arrives at startup; later replies must not move the
    /// user's current selection.
    pub(super) fn use_config_snapshot(&mut self, snapshot: nxa_wire::ConfigSnapshot, boot: bool) {
        let Some(config) = config_from_snapshot(&snapshot) else {
            self.state
                .notice("stdio backend returned an invalid configuration snapshot");
            return;
        };
        if boot {
            self.active_model = boot_model(&config);
        }
        let show_reasoning = config.show_reasoning();
        let mut modes = vec![AgentMode::plan(), AgentMode::build()];
        modes.extend(config.modes().iter().cloned());
        let default_mode = config.default_mode().map(str::to_owned);
        *self
            .user_config
            .lock()
            .expect("user configuration lockable") = UserConfigDocument { config, path: None };
        self.state.set_reasoning_visible(show_reasoning);
        self.state.set_modes(modes, default_mode.as_deref());
        self.sync_model_display();
        self.sync_live_binding();
    }
    /// Attaches the slot's shared selection, syncs it, and reports the
    /// resolved wiring to the transcript. Production slots call this once,
    /// right after [`Frontend::with_config`].
    pub(super) fn attach_live(
        &mut self,
        selection: RunSelection,
        tools_root: Option<&std::path::Path>,
        execution: ExecutionMode,
    ) {
        self.execution = execution;
        self.selection = Some(selection);
        self.sync_live_binding();
        let message = {
            let selection = self.selection.as_ref().expect("selection attached");
            let provider = selection.provider_notice();
            let tools = execution_report_policy_text(self.execution_report, tools_root);
            let mut notice = format!("wiring: {provider}; {tools}");
            if tools_root.is_some() {
                match (self.execution_report, self.tool_network_access) {
                    (Some(ExecutionReport::Strict), true)
                    | (Some(ExecutionReport::Development), true) => {
                        notice.push_str("; tool network enabled (host reachability)")
                    }
                    (Some(ExecutionReport::Container), true) => notice
                        .push_str("; tool network enabled (experimental public-egress gateway)"),
                    (Some(ExecutionReport::Unrestricted), true) => {
                        notice.push_str("; tool network enabled (OS networking permissions)")
                    }
                    (
                        Some(
                            ExecutionReport::Container
                            | ExecutionReport::Strict
                            | ExecutionReport::Development
                            | ExecutionReport::Unrestricted,
                        ),
                        false,
                    ) => notice.push_str("; tool network disabled (providers unaffected)"),
                    _ => {}
                }
            }
            notice
        };
        self.state.notice(&message);
    }
    /// Mirrors the current document and selection into the runtime's shared
    /// selection, so the next run resolves what the header shows. No-op
    /// without a production handle (unit tests).
    pub(super) fn sync_live_binding(&mut self) {
        let config = self.config_snapshot();
        if let Some(selection) = &self.selection {
            selection.sync(config, self.active_model.clone());
        }
    }
    /// Freezes the current provider/model choice before dispatch. The
    /// provider consumes this snapshot on its first call for the run.
    pub(super) fn prepare_run_selection(&mut self) -> bool {
        self.selection
            .as_ref()
            .is_some_and(RunSelection::prepare_run)
    }
    pub(super) fn clear_unaccepted_selection(&mut self, owns_pending: bool) {
        if let Some(selection) = &self.selection {
            selection.clear_unaccepted(owns_pending);
        }
    }
    pub(super) fn bind_pending_selection(&mut self, run: &RunId) {
        if let Some(selection) = &self.selection {
            selection.bind_pending(run);
        }
    }
    pub(super) fn clear_unconsumed_selection(&mut self, run: &RunId) {
        if let Some(selection) = &self.selection {
            selection.clear_unconsumed(run);
        }
    }
    pub(super) async fn clear_finalized_pending_selection(&mut self, backend: &BackendSession) {
        let run = self
            .selection
            .as_ref()
            .and_then(RunSelection::pending_run_id);
        let Some(run) = run else {
            return;
        };
        let command = GetSnapshotCommand {
            request: self.next_request(),
            run: run.clone(),
        };
        let (_, snapshot) = backend.get_snapshot(command).await;
        if snapshot.is_some_and(|snapshot| snapshot.lifecycle() != nxa_core::RunLifecycle::Active) {
            self.clear_unconsumed_selection(&run);
        }
    }
    /// Advances the active model through the configured models in admission
    /// order, wrapping at the end. With nothing configured this reports that
    /// fact and changes nothing: cycling an empty list must not clear or
    /// invent a selection.
    pub(super) fn cycle_model(&mut self) {
        let config = self.config_snapshot();
        let ids: Vec<&str> = config
            .models()
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        if ids.is_empty() {
            self.state.notice("no configured models");
            return;
        }
        let next = match self
            .active_model
            .as_deref()
            .and_then(|current| ids.iter().position(|id| *id == current))
        {
            Some(index) => ids[(index + 1) % ids.len()],
            // No usable selection yet: start at the first configured model.
            None => ids[0],
        };
        self.active_model = Some(next.to_owned());
        self.state.notice(&format!("model: {next}"));
        self.note_stdio_model_change();
        self.sync_model_display();
        self.sync_live_binding();
    }
    /// A model switch during a stdio conversation applies to the next run
    /// when the child supports per-run selection. Only an older child that
    /// binds at `session.create` needs the static limitation notice.
    pub(super) fn note_stdio_model_change(&mut self) {
        if self.backend_is_stdio && !self.stdio_submit_model && !self.stdio_model_notice_shown {
            self.stdio_model_notice_shown = true;
            self.state
                .notice("stdio backend: model changes apply to the next new conversation");
        }
    }
    /// Selects exactly the named configured model, mirroring it into the
    /// display and live binding. Unknown ids report the available list and
    /// change nothing: a failed switch never invents or clears a selection.
    pub(super) fn select_model(&mut self, name: &str) {
        let config = self.config_snapshot();
        if config.model(name).is_some() {
            self.active_model = Some(name.to_owned());
            self.sync_model_display();
            self.sync_live_binding();
            self.state.notice(&format!("model: {name}"));
            self.note_stdio_model_change();
        } else {
            let mut ids: Vec<&str> = config
                .models()
                .iter()
                .map(|entry| entry.id.as_str())
                .collect();
            ids.sort_unstable();
            if ids.is_empty() {
                self.state.notice("unknown model (no configured models)");
            } else {
                self.state
                    .notice(&format!("unknown model: available: {}", ids.join(", ")));
            }
        }
    }
    /// Opens the searchable model picker over the configured models, or
    /// reports that nothing is configured. Shared by bare `:model` and `:m`.
    pub(super) fn open_model_picker(&mut self) {
        let config = self.config_snapshot();
        let choices: Vec<ModelChoice> = config
            .models()
            .iter()
            .map(|entry| ModelChoice {
                id: entry.id.clone(),
                provider: entry.provider.clone(),
            })
            .collect();
        if choices.is_empty() {
            self.state.notice("no configured models");
        } else {
            self.state.open_model_picker(choices);
        }
    }
    /// Mirrors the selected model (and its provider, when the id still
    /// resolves) into presentation state. Unknown ids clear the display
    /// instead of showing a stale name.
    pub(super) fn sync_model_display(&mut self) {
        let config = self.config_snapshot();
        let display = self.active_model.as_deref().and_then(|id| {
            if let Some((source, name)) = nxa_config::presets::free_model(id) {
                return Some((name.to_owned(), format!("Free · {}", source.name)));
            }
            config
                .model(id)
                .map(|entry| (id.to_owned(), entry.provider.clone()))
        });
        match display {
            Some((model, provider)) => {
                self.state.set_active_model(Some(model), Some(provider));
            }
            None => self.state.set_active_model(None, None),
        }
    }
    /// Records the active model as recently used and writes the document
    /// back. Called when a run reaches its terminal outcome, so the recents
    /// list reflects runs that actually ran.
    ///
    /// Every failure here is a transcript notice: the model list is a
    /// convenience, so a document that cannot be read back or written must
    /// never take down a session that already produced its output. A failed
    /// save keeps the recorded use in memory; an invalid or unreadable
    /// document is reported without replacing it.
    pub(super) fn record_model_use(&mut self, run: &RunId) {
        let Some(id) = self.run_models.remove(run) else {
            return;
        };
        if nxa_config::presets::free_model(&id).is_some() {
            return;
        }
        if let Some(config) = self.stdio_config.clone() {
            match config.record_use(&id) {
                Ok(snapshot) => self.use_config_snapshot(snapshot, false),
                Err(error) => {
                    if let Some(snapshot) = error.snapshot {
                        self.use_config_snapshot(*snapshot, false);
                    }
                    if error.kind == ConfigOpFailureKind::SaveFailed {
                        self.state.notice("config save failed");
                    }
                }
            }
            return;
        }
        #[cfg(not(feature = "in-process"))]
        {
            self.state.notice(
                "Saving model use requires a paired nxa-headless with the config capability",
            );
        }
        #[cfg(feature = "in-process")]
        {
            let save_failed = {
                let mut document = self
                    .user_config
                    .lock()
                    .expect("user configuration lockable");
                if document.config.model(&id).is_none() {
                    return;
                }
                // Keep mutation and writeback serialized so concurrent terminal
                // outcomes cannot persist stale snapshots over one another.
                match document.path.clone() {
                    None => document.config.record_use(&id).is_err(),
                    Some(path) => {
                        update_config(&path, &mut document.config, |fresh| fresh.record_use(&id))
                            .is_err()
                    }
                }
            };
            if save_failed {
                self.state.notice("config save failed");
            }
        }
    }
    pub(super) fn toggle_reasoning(&mut self) {
        let show = !self.state.reasoning_visible();
        self.state.set_reasoning_visible(show);
        if let Some(config) = self.stdio_config.clone() {
            match config.set_show_reasoning(show) {
                Ok(snapshot) => self.use_config_snapshot(snapshot, false),
                Err(error) => {
                    if let Some(snapshot) = error.snapshot {
                        self.use_config_snapshot(*snapshot, false);
                    }
                    self.state
                        .notice("reasoning visibility changed; config save failed");
                    return;
                }
            }
            self.state.notice(if show {
                "reasoning expanded · Ctrl+R folds"
            } else {
                "reasoning folded · Ctrl+R expands"
            });
            return;
        }
        #[cfg(not(feature = "in-process"))]
        {
            self.state.notice(
                "Reasoning settings require a paired nxa-headless with the config capability",
            );
        }
        #[cfg(feature = "in-process")]
        {
            let save_failed = {
                let mut document = self
                    .user_config
                    .lock()
                    .expect("user configuration lockable");
                match document.path.clone() {
                    None => {
                        document.config.set_show_reasoning(show);
                        false
                    }
                    Some(path) => update_config(&path, &mut document.config, |fresh| {
                        fresh.set_show_reasoning(show);
                        Ok::<(), nxa_config::ConfigError>(())
                    })
                    .is_err(),
                }
            };
            self.state.notice(if save_failed {
                "reasoning visibility changed; config save failed"
            } else if show {
                "reasoning expanded · Ctrl+R folds"
            } else {
                "reasoning folded · Ctrl+R expands"
            });
        }
    }
}
