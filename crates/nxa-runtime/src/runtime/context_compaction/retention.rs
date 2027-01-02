use nxa_context::recent_retention_tokens;
use nxa_core::ContextCompactionStrategy;

use crate::runtime::session::source_is_archived;
use crate::runtime::{ActiveRun, Shared};

use super::budget::over_byte_budget;

/// Soft post-compaction occupancy target from the usable token window
/// (`window - generation reserve`). It is never capped by the hard request
/// byte guard: a 1M-token window therefore targets the configured percentage
/// of its usable tokens rather than an implicit ~44k-token byte estimate.
pub(crate) fn compaction_target(active: &ActiveRun, window: u64, target_percent: u8) -> u64 {
    let usable = window.saturating_sub(active.context_management.output_reserve_tokens(window));
    usable.saturating_mul(u64::from(target_percent)) / 100
}
/// Retention tail expressed in raw estimator tokens. The planner uses the raw
/// tokenizer-independent estimate internally; the runtime applies the active
/// calibrated scale so the protected tail matches the request budget.
pub(crate) fn summary_recent_retention(active: &ActiveRun, window: u64, output: u64) -> u64 {
    let desired = recent_retention_tokens(window, output);
    desired
        .saturating_mul(1_000)
        .div_ceil(active.token_estimator.scale_millis().max(1))
}
/// Whether archived summarization can replace uncertainty-pinned history with
/// compact execution evidence, making a hard byte-projection failure deferrable
/// to request preparation instead of terminating the run.
pub(crate) fn archived_summary_available(shared: &Shared, active: &ActiveRun) -> bool {
    source_is_archived(shared, active)
        && active.continuation.is_none()
        && active.context_management.window.is_some()
        && active.context_management.policy.strategy() == ContextCompactionStrategy::Summarize
}
pub(crate) fn byte_projection_deferred(shared: &Shared, active: &ActiveRun) -> bool {
    over_byte_budget(active) && archived_summary_available(shared, active)
}
