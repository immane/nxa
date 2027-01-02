use super::*;

impl Runtime {
    pub(super) async fn quarantine_provider(
        &self,
        run: &RunId,
        handle: JoinHandle<Vec<ProviderEvent>>,
    ) {
        self.quarantine_provider_handles(run, vec![handle]).await;
    }
    pub(super) async fn quarantine_provider_handles(
        &self,
        run: &RunId,
        handles: Vec<JoinHandle<Vec<ProviderEvent>>>,
    ) {
        if handles.is_empty() {
            return;
        }
        let quarantine_id = {
            let mut state = self.shared.state.lock().await;
            state.quarantine(run)
        };
        let shared = self.shared.clone();
        tokio::spawn(async move {
            for handle in handles {
                let _ = handle.await;
            }
            let mut state = shared.state.lock().await;
            state.release_quarantine(quarantine_id);
            shared.terminal_changed.notify_waiters();
        });
    }
    pub(super) async fn quarantine_tool(
        &self,
        run: &RunId,
        call: CallId,
        handle: JoinHandle<(ToolOutcome, BackendState)>,
    ) {
        let quarantine_id = {
            let mut state = self.shared.state.lock().await;
            state.quarantine(run)
        };
        let shared = self.shared.clone();
        let run = run.clone();
        tokio::spawn(async move {
            let joined = handle.await;
            let mut state = shared.state.lock().await;
            state.release_quarantine(quarantine_id);
            shared.terminal_changed.notify_waiters();
            // A worker can return after the runtime stopped waiting. If its
            // shared backend is now unusable, stop an active run before it
            // dispatches again; a future run is also protected by the
            // pre-dispatch backend check.
            if let Ok((_, backend)) = &joined
                && *backend == BackendState::Unavailable
                && let Some(active) = state.active.as_mut().filter(|active| active.run == run)
                && active.terminal.is_none()
            {
                active.terminal = Some(RunOutcome::Failed);
                active.terminal_error = Some(runtime_error(
                    ErrorCategory::ToolFailure,
                    "tool backend became unavailable after delayed worker completion",
                ));
                active.wake.notify_one();
            }
            // Late evidence is folded into the retained snapshot without a
            // duplicate ToolFinished event. Only an inconclusive effect is
            // refined; a recorded known effect is never rewritten.
            if let Ok((outcome, _)) = joined
                && let Some(last) = state.last.as_mut()
                && last.run == run
                && let Some(summary) = last
                    .outcomes
                    .iter_mut()
                    .find(|summary| summary.call == call)
                && summary.effect == EffectState::Unknown
            {
                summary.status = outcome.status();
                summary.effect = outcome.effect();
                summary.evidence = outcome.evidence();
            }
        });
    }
}
