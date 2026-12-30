//! Host-owned projection of a scoped store into a single run.
use nxa_core::{RunId, SessionId};
use nxa_extensions::contribution::*;
use nxa_runtime::runtime::{ContextFrame, ContextSource};
use std::sync::{Arc, Mutex};

/// The host supplies monotonic time and live authorization, never the peer.
/// Adapters must not perform I/O or reenter the runtime in these callbacks.
pub struct ScopedContext {
    pub project: String,
    pub store: Arc<Mutex<ContributionStore>>,
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub authorized: Arc<dyn Fn(&Contribution) -> bool + Send + Sync>,
    /// Resolve a registered hook to a separately authorized data source.
    pub hook_grant: Arc<HookGrant>,
}

pub type HookGrant = dyn Fn(&str) -> Option<(Attribution, u64)> + Send + Sync;

impl ContextSource for ScopedContext {
    fn contribute(&self, session: &SessionId, run: &RunId, hook: &str, text: &str) -> bool {
        let Some((identity, expires_at_ms)) = (self.hook_grant)(hook) else {
            return false;
        };
        let Ok(mut store) = self.store.try_lock() else {
            return false;
        };
        let scope = store.scope();
        if scope.project != self.project
            || scope.session != session.as_str()
            || scope.run != run.as_str()
        {
            return false;
        }
        let revision = match store.get(&identity, hook) {
            Some(old) if old.content() == text => old.revision(),
            Some(old) => old.revision().saturating_add(1),
            None => 1,
        };
        store
            .admit(
                ContributionAuthority::engine(identity, Trust::Untrusted),
                ContributionDraft {
                    kind: ContributionKind::Document,
                    key: hook.to_owned(),
                    revision,
                    content: text.to_owned(),
                    priority: 0,
                    expires_at_ms,
                },
                (self.now_ms)(),
            )
            .is_ok()
    }

    fn select(
        &self,
        session: &SessionId,
        run: &RunId,
        bytes: usize,
        tokens: u64,
    ) -> Vec<ContextFrame> {
        let Ok(store) = self.store.try_lock() else {
            return Vec::new();
        };
        let scope = store.scope();
        if scope.project != self.project
            || scope.session != session.as_str()
            || scope.run != run.as_str()
        {
            return Vec::new();
        }
        let budget = Budget {
            max_bytes: bytes.saturating_sub(MAX_CONTRIBUTIONS),
            max_tokens: tokens,
        };
        let selected = store.select((self.now_ms)(), budget);
        selected
            .contributions
            .into_iter()
            .filter(|entry| (self.authorized)(entry))
            .map(|entry| match (entry.kind(), entry.trust()) {
                (ContributionKind::Instructions, Trust::Trusted) => {
                    ContextFrame::TrustedInstruction(entry.framed())
                }
                _ => ContextFrame::Data(entry.framed()),
            })
            .collect()
    }
}
