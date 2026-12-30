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
        let authority = ContributionAuthority::engine(identity, Trust::Untrusted);
        let now_ms = (self.now_ms)();
        let (draft, preview) = {
            let Ok(store) = self.store.try_lock() else {
                return false;
            };
            if !matches_scope(&store, &self.project, session, run) {
                return false;
            }
            let revision = hook_revision(&store, authority.attribution(), hook, text);
            let draft = ContributionDraft {
                kind: ContributionKind::Document,
                key: hook.to_owned(),
                revision,
                content: text.to_owned(),
                priority: 0,
                expires_at_ms,
            };
            let Ok(preview) = store.preview_admission(&authority, &draft, now_ms) else {
                return false;
            };
            (draft, preview)
        };
        if !(self.authorized)(&preview) {
            return false;
        }
        let admit_now = (self.now_ms)();
        let Ok(mut store) = self.store.try_lock() else {
            return false;
        };
        if !matches_scope(&store, &self.project, session, run)
            || hook_revision(&store, authority.attribution(), hook, text) != draft.revision
        {
            return false;
        }
        store.admit(authority, draft, admit_now).is_ok()
    }

    fn select(
        &self,
        session: &SessionId,
        run: &RunId,
        bytes: usize,
        tokens: u64,
    ) -> Vec<ContextFrame> {
        let now_ms = (self.now_ms)();
        let candidates = {
            let Ok(store) = self.store.try_lock() else {
                return Vec::new();
            };
            if !matches_scope(&store, &self.project, session, run) {
                return Vec::new();
            }
            store.live_candidates(now_ms)
        };
        let approved: Vec<Contribution> = candidates
            .into_iter()
            .filter(|entry| (self.authorized)(entry))
            .collect();
        if approved.is_empty() {
            return Vec::new();
        }
        let select_now = (self.now_ms)();
        let selected: Vec<Contribution> = {
            let Ok(store) = self.store.try_lock() else {
                return Vec::new();
            };
            if !matches_scope(&store, &self.project, session, run) {
                return Vec::new();
            }
            let budget = Budget {
                max_bytes: bytes.saturating_sub(MAX_CONTRIBUTIONS),
                max_tokens: tokens,
            };
            store
                .select_approved(select_now, budget, &approved)
                .contributions
                .into_iter()
                .cloned()
                .collect()
        };
        selected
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

fn matches_scope(
    store: &ContributionStore,
    project: &str,
    session: &SessionId,
    run: &RunId,
) -> bool {
    let scope = store.scope();
    scope.project == project && scope.session == session.as_str() && scope.run == run.as_str()
}

fn hook_revision(
    store: &ContributionStore,
    attribution: &Attribution,
    hook: &str,
    text: &str,
) -> u64 {
    match store.get(attribution, hook) {
        Some(old) if old.content() == text => old.revision(),
        Some(old) => old.revision().saturating_add(1),
        None => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use nxa_core::{RunId, SessionId};
    use nxa_extensions::contribution::{
        Attribution, ContextScope, Contribution, ContributionAuthority, ContributionDraft,
        ContributionKind, ContributionLimits, ContributionStore, MAX_CONTRIBUTIONS, Trust,
    };
    use nxa_extensions::control::OperationScope;
    use nxa_runtime::runtime::ContextSource;

    fn scope() -> ContextScope {
        ContextScope {
            project: "project".into(),
            session: "session".into(),
            run: "run".into(),
        }
    }

    fn attribution(source: &str) -> Attribution {
        Attribution::for_engine(
            OperationScope {
                principal: "principal".into(),
                installation: "install".into(),
                generation: 1,
            },
            "connection",
            source,
        )
        .unwrap()
    }

    fn add(
        store: &mut ContributionStore,
        source: &str,
        key: &str,
        content: &str,
        priority: u8,
    ) -> Contribution {
        let authority = ContributionAuthority::engine(attribution(source), Trust::Untrusted);
        store
            .admit(
                authority.clone(),
                ContributionDraft {
                    kind: ContributionKind::Document,
                    key: key.into(),
                    revision: 1,
                    content: content.into(),
                    priority,
                    expires_at_ms: 1_000,
                },
                0,
            )
            .unwrap();
        store.get(authority.attribution(), key).unwrap().clone()
    }

    fn ids() -> (SessionId, RunId) {
        (
            SessionId::new("session").unwrap(),
            RunId::new("run").unwrap(),
        )
    }

    #[test]
    fn select_authorizes_before_budget_without_holding_locks() {
        let mut store = ContributionStore::new(scope(), ContributionLimits::default()).unwrap();
        let high = add(
            &mut store,
            "high-source",
            "high",
            "a much longer high-priority body",
            200,
        );
        add(&mut store, "low-source", "low", "low", 1);
        let store = Arc::new(Mutex::new(store));
        let now_unlocked = Arc::new(AtomicBool::new(true));
        let auth_unlocked = Arc::new(AtomicBool::new(true));
        let authorization_calls = Arc::new(AtomicUsize::new(0));

        let probe = Arc::clone(&store);
        let unlocked = Arc::clone(&now_unlocked);
        let now_ms: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(move || {
            unlocked.fetch_and(probe.try_lock().is_ok(), Ordering::SeqCst);
            0
        });
        let probe = Arc::clone(&store);
        let unlocked = Arc::clone(&auth_unlocked);
        let calls = Arc::clone(&authorization_calls);
        let authorized: Arc<dyn Fn(&Contribution) -> bool + Send + Sync> = Arc::new(move |entry| {
            unlocked.fetch_and(probe.try_lock().is_ok(), Ordering::SeqCst);
            calls.fetch_add(1, Ordering::SeqCst);
            entry.attribution().source() == "low-source"
        });
        let hook_grant: Arc<HookGrant> = Arc::new(|_: &str| None);
        let context = ScopedContext {
            project: "project".into(),
            store,
            now_ms,
            authorized,
            hook_grant,
        };
        let (session, run) = ids();
        let frames = ContextSource::select(
            &context,
            &session,
            &run,
            high.cost().bytes + MAX_CONTRIBUTIONS,
            high.cost().tokens,
        );
        assert_eq!(frames.len(), 1);
        match &frames[0] {
            ContextFrame::Data(text) => {
                assert!(text.contains("low-source"));
                assert!(!text.contains("high-source"));
            }
            ContextFrame::TrustedInstruction(_) => panic!("untrusted data was promoted"),
        }
        assert!(authorization_calls.load(Ordering::SeqCst) >= 1);
        assert!(now_unlocked.load(Ordering::SeqCst));
        assert!(
            auth_unlocked.load(Ordering::SeqCst),
            "external authorization predicates must run without the store lock"
        );
    }

    #[test]
    fn selection_rechecks_authorization_before_delivery() {
        let mut store = ContributionStore::new(scope(), ContributionLimits::default()).unwrap();
        add(&mut store, "high-source", "high", "high body", 200);
        add(&mut store, "low-source", "low", "low body", 1);
        let store = Arc::new(Mutex::new(store));
        let high_calls = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&high_calls);
        let authorized: Arc<dyn Fn(&Contribution) -> bool + Send + Sync> = Arc::new(move |entry| {
            if entry.attribution().source() == "high-source" {
                calls.fetch_add(1, Ordering::SeqCst) == 0
            } else {
                true
            }
        });
        let hook_grant: Arc<HookGrant> = Arc::new(|_: &str| None);
        let context = ScopedContext {
            project: "project".into(),
            store,
            now_ms: Arc::new(|| 0),
            authorized,
            hook_grant,
        };
        let (session, run) = ids();
        let frames = ContextSource::select(&context, &session, &run, 10_000, 10_000);
        assert_eq!(high_calls.load(Ordering::SeqCst), 2);
        assert_eq!(frames.len(), 1);
        match &frames[0] {
            ContextFrame::Data(text) => assert!(text.contains("low-source")),
            ContextFrame::TrustedInstruction(_) => panic!("untrusted data was promoted"),
        }
    }

    #[test]
    fn hook_admission_authorizes_before_storing_without_holding_locks() {
        let store = Arc::new(Mutex::new(
            ContributionStore::new(scope(), ContributionLimits::default()).unwrap(),
        ));
        let allowed = Arc::new(AtomicBool::new(false));
        let now_unlocked = Arc::new(AtomicBool::new(true));
        let auth_unlocked = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));

        let probe = Arc::clone(&store);
        let unlocked = Arc::clone(&now_unlocked);
        let now_ms: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(move || {
            unlocked.fetch_and(probe.try_lock().is_ok(), Ordering::SeqCst);
            0
        });
        let probe = Arc::clone(&store);
        let unlocked = Arc::clone(&auth_unlocked);
        let allowed_flag = Arc::clone(&allowed);
        let calls_flag = Arc::clone(&calls);
        let authorized: Arc<dyn Fn(&Contribution) -> bool + Send + Sync> = Arc::new(move |entry| {
            unlocked.fetch_and(probe.try_lock().is_ok(), Ordering::SeqCst);
            calls_flag.fetch_add(1, Ordering::SeqCst);
            entry.key() == "hook-1" && allowed_flag.load(Ordering::SeqCst)
        });
        let identity = attribution("hook-source");
        let hook_grant: Arc<HookGrant> =
            Arc::new(move |hook: &str| (hook == "hook-1").then(|| (identity.clone(), 1_000)));
        let context = ScopedContext {
            project: "project".into(),
            store: Arc::clone(&store),
            now_ms,
            authorized,
            hook_grant,
        };
        let (session, run) = ids();
        assert!(!ContextSource::contribute(
            &context, &session, &run, "hook-1", "payload"
        ));
        assert_eq!(store.lock().unwrap().len(), 0);
        assert!(calls.load(Ordering::SeqCst) >= 1);

        allowed.store(true, Ordering::SeqCst);
        assert!(ContextSource::contribute(
            &context, &session, &run, "hook-1", "payload"
        ));
        assert_eq!(store.lock().unwrap().len(), 1);
        assert!(now_unlocked.load(Ordering::SeqCst));
        assert!(auth_unlocked.load(Ordering::SeqCst));
    }
}
