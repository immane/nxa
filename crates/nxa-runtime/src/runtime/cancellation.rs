use super::*;

impl Runtime {
    // Signal the same workers as cancellation without impersonating an
    // operator cancel. Explicit cancellation still wins terminal arbitration.
    pub(super) async fn withdraw_authority(&self, run: &RunId) {
        let mut state = self.shared.state.lock().await;
        if let Some(active) = state.active.as_mut().filter(|a| &a.run == run) {
            if active.terminal.is_none() {
                active.terminal = Some(RunOutcome::Refused);
                active.authority_withdrawn = true;
            }
            active.token.cancel();
            active.explorations.cancel_all();
            active.wake.notify_one();
        }
    }
    /// Stops future dispatch and signals active work. Idempotent: repeats
    /// never double-dispatch or double-record. Cancellation is cooperative:
    /// a blocking worker is not preempted, but the live token is observable
    /// and the run deadline remains the hard bound.
    pub async fn cancel(&self, command: CancelCommand) -> CommandResponse {
        let mut state = self.shared.state.lock().await;
        match state.active.as_mut() {
            Some(active) if active.run == command.run => {
                active.cancelled = true;
                active.token.cancel();
                active.explorations.cancel_all();
                active.wake.notify_one();
                CommandResponse::new(
                    command.request.clone(),
                    CommandReply::Accepted,
                    Some(active.run.clone()),
                )
            }
            _ => self.stale_or_finalized(&state, &command.request, &command.run),
        }
    }
}
