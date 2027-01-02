use super::*;

/// Consume watchdog: the runtime's own remaining run-duration budget plus
/// [`WATCHDOG_SLACK`]. It must never cut a run short of the runtime deadline.
pub(super) fn watchdog_budget(remaining: Duration) -> Duration {
    remaining.saturating_add(WATCHDOG_SLACK)
}
/// Requests cancellation of `run`, bounded by `budget` so a wedged runtime
/// cannot hold the error path open. The static request id is valid by
/// construction; the reply is intentionally ignored because the caller is
/// already on an error path, but the request itself is never skipped.
pub(super) async fn request_cancel(runtime: &Runtime, run: &RunId, budget: Duration) {
    let Ok(request) = RequestId::new("req-headless-cancel") else {
        return;
    };
    let command = CancelCommand {
        request,
        run: run.clone(),
    };
    let _ = tokio::time::timeout(budget, runtime.cancel(command)).await;
}
