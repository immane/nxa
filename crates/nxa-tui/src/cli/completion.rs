use super::*;

impl Frontend {
    pub(super) fn refresh_file_completions(&mut self) {
        let Some((_, _, query)) = self.state.composer_at_token() else {
            self.cancel_file_completions();
            return;
        };
        if let Some(client) = self.stdio_path_completion.clone() {
            if self.state.project_dir().is_none() {
                self.cancel_file_completions();
                return;
            }
            self.completion_generation = self.completion_generation.wrapping_add(1);
            let generation = self.completion_generation;
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let Ok(handle) = tokio::runtime::Handle::try_current() else {
                // Production stdio slots always run inside the frontend
                // runtime; without one, never fall back to a local scan.
                self.pending_completion = None;
                return;
            };
            let request_query = query.clone();
            handle.spawn(async move {
                let result = client
                    .complete_paths(&request_query, nxa_core::PROJECT_COMPLETION_MAX_RESULTS)
                    .await;
                let _ = sender.send(result);
            });
            self.pending_completion = Some(PendingCompletion {
                generation,
                query,
                receiver,
            });
            return;
        }
        let Some(root) = self.state.project_dir() else {
            self.state.clear_completions();
            return;
        };
        #[cfg(feature = "in-process")]
        {
            let completion = nxa_tui_local::find_project_paths(std::path::Path::new(root), &query);
            self.apply_completion_paths(completion);
        }
        #[cfg(not(feature = "in-process"))]
        {
            let _ = root;
            self.state.clear_completions();
            if !self.completion_unavailable_noticed {
                self.completion_unavailable_noticed = true;
                self.state.notice(
                    "Path completion requires a paired nxa-headless with the project-complete capability",
                );
            }
        }
    }
    /// Drops any in-flight child completion and the visible candidates.
    pub(super) fn cancel_file_completions(&mut self) {
        self.completion_generation = self.completion_generation.wrapping_add(1);
        self.pending_completion = None;
        self.state.clear_completions();
    }
    /// Polls the in-flight child completion without blocking input. A reply
    /// for an older generation or prefix is ignored.
    pub(super) fn poll_file_completions(&mut self) -> bool {
        let Some(pending) = self.pending_completion.as_mut() else {
            return false;
        };
        match pending.receiver.try_recv() {
            Ok(Ok(completion)) => {
                let generation = pending.generation;
                let query = pending.query.clone();
                self.pending_completion = None;
                let current_query = self.state.composer_at_token().map(|(_, _, query)| query);
                if generation != self.completion_generation
                    || current_query.as_deref() != Some(query.as_str())
                {
                    return false;
                }
                self.apply_completion_paths(completion.paths);
                true
            }
            Ok(Err(_)) => {
                self.pending_completion = None;
                self.state.clear_completions();
                true
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => false,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.pending_completion = None;
                false
            }
        }
    }
    pub(super) fn apply_completion_paths(&mut self, paths: Vec<String>) {
        self.state.set_completion_items(
            paths
                .into_iter()
                .map(|path| CompletionItem {
                    info: if path.ends_with('/') {
                        "Directory · continue path".to_owned()
                    } else {
                        "Project file · reference only".to_owned()
                    },
                    label: path.clone(),
                    insert: path,
                })
                .collect(),
        );
    }
    pub(super) fn accept_completion(&mut self) {
        let Some(candidate) = self
            .state
            .selected_completion()
            .map(|candidate| candidate.insert.clone())
        else {
            return;
        };
        if self.state.command_line().is_none()
            && let Some((start, end, _)) = self.state.composer_at_token()
        {
            self.state.complete_composer_token(start, end, &candidate);
            return;
        }
        self.state.set_command_line(candidate);
        self.state.clear_completions();
    }
}
