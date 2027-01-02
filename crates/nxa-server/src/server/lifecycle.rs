//! Trusted host boundary. Never forward session identities to an unscoped peer.
use super::{Server, SessionError};
use nxa_core::SessionId;
use nxa_core::hooks::{
    HookFailure, HookPoint, HookRegistration, HookResolution, HostGate, MAX_HOOKS_PER_POINT,
    resolve_hooks,
};
use nxa_runtime::runtime::HookFuture;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc::SyncSender};
use std::time::Duration;

#[derive(Clone)]
pub struct SessionHook {
    pub registration: HookRegistration,
    /// Construct a cancellable future without blocking the admission thread.
    pub invoke: Arc<dyn Fn(&SessionId) -> HookFuture + Send + Sync>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionNotice {
    Created(SessionId),
    Restored(SessionId),
    Closed(SessionId),
}

pub struct SessionLifecycle {
    hooks: Vec<SessionHook>,
    notices: SyncSender<SessionNotice>,
    reports: Option<SyncSender<(SessionId, HookPoint, HookResolution)>>,
    runtime: OnceLock<tokio::runtime::Handle>,
    lost: AtomicU64,
}

impl SessionLifecycle {
    pub fn new(
        hooks: Vec<SessionHook>,
        notices: SyncSender<SessionNotice>,
    ) -> Result<Self, &'static str> {
        for (index, hook) in hooks.iter().enumerate() {
            let point = hook.registration.point();
            if !matches!(
                point,
                HookPoint::BeforeSessionCreate
                    | HookPoint::BeforeSessionRestore
                    | HookPoint::SessionClose
            ) || hooks[..index]
                .iter()
                .any(|h| h.registration.id() == hook.registration.id())
                || hooks[..index]
                    .iter()
                    .filter(|h| h.registration.point() == point)
                    .count()
                    >= MAX_HOOKS_PER_POINT
            {
                return Err("invalid session hook registration");
            }
        }
        Ok(Self {
            hooks,
            notices,
            reports: None,
            runtime: OnceLock::new(),
            lost: AtomicU64::new(0),
        })
    }

    pub(super) fn bind_runtime(&self, handle: &tokio::runtime::Handle) {
        let _ = self.runtime.set(handle.clone());
    }

    /// Close review is best-effort and never delays release or publication.
    /// The callback still has its own bounded timeout and drops with the
    /// runtime if the server shuts down.
    pub(super) fn observe_close(self: &Arc<Self>, session: SessionId) {
        let hooks: Vec<SessionHook> = self
            .hooks
            .iter()
            .filter(|hook| hook.registration.point() == HookPoint::SessionClose)
            .cloned()
            .collect();
        let Some(handle) = self.runtime.get().cloned() else {
            return;
        };
        if hooks.is_empty() {
            return;
        }
        let reports = self.reports.clone();
        handle.spawn(async move {
            let mut replies = Vec::with_capacity(hooks.len());
            for hook in hooks {
                let timeout = Duration::from_millis(hook.registration.timeout_ms());
                let outcome = tokio::time::timeout(timeout, (hook.invoke)(&session))
                    .await
                    .unwrap_or(Err(HookFailure::Timeout));
                replies.push(hook.registration.reply(outcome));
            }
            let resolution =
                resolve_hooks(HookPoint::SessionClose, &replies, &mut Default::default());
            if let Some(reports) = reports {
                let _ = reports.try_send((session, HookPoint::SessionClose, resolution));
            }
        });
    }

    /// Optional trusted diagnostics, independent of publication notices.
    /// A full or disconnected receiver cannot influence admission.
    #[must_use]
    pub fn with_reports(
        mut self,
        reports: SyncSender<(SessionId, HookPoint, HookResolution)>,
    ) -> Self {
        self.reports = Some(reports);
        self
    }

    /// Reconcile from live state on any change. A notice is never a receipt.
    pub fn lost_notices(&self) -> u64 {
        self.lost.load(Ordering::Acquire)
    }

    pub(super) fn publish(&self, notice: SessionNotice) {
        if self.notices.try_send(notice).is_err() {
            self.lost.fetch_add(1, Ordering::Release);
        }
    }

    pub(super) fn check(
        &self,
        handle: &tokio::runtime::Handle,
        session: &SessionId,
        restore: bool,
    ) -> Result<(), SessionError> {
        self.bind_runtime(handle);
        let point = if restore {
            HookPoint::BeforeSessionRestore
        } else {
            HookPoint::BeforeSessionCreate
        };
        let mut replies = Vec::new();
        for hook in self
            .hooks
            .iter()
            .filter(|h| h.registration.point() == point)
        {
            let timeout = Duration::from_millis(hook.registration.timeout_ms());
            let started = std::time::Instant::now();
            let mut result = handle.block_on(async {
                tokio::time::timeout(timeout, (hook.invoke)(session))
                    .await
                    .unwrap_or(Err(HookFailure::Timeout))
            });
            if started.elapsed() >= timeout {
                result = Err(HookFailure::Timeout);
            }
            replies.push(hook.registration.reply(result));
        }
        let resolution = resolve_hooks(point, &replies, &mut Default::default());
        let gate = resolution.combine(HostGate::Proceed);
        if !replies.is_empty()
            && let Some(reports) = &self.reports
        {
            let _ = reports.try_send((session.clone(), point, resolution));
        }
        if gate != HostGate::Proceed {
            return Err(SessionError::new(403, "session admission refused"));
        }
        Ok(())
    }
}

impl Server {
    pub fn set_session_lifecycle(&mut self, lifecycle: Arc<SessionLifecycle>) {
        lifecycle.bind_runtime(&self.handle);
        self.lifecycle = Some(lifecycle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_core::hooks::{HookDiagnostic, HookOutcome};
    use std::sync::mpsc::sync_channel;

    #[test]
    fn close_review_runs_detached_and_reports_best_effort() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let session = SessionId::new("closing").unwrap();
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let hook_barrier = Arc::clone(&barrier);
        let (tx, rx) = sync_channel(1);
        let hook = SessionHook {
            registration: HookRegistration::new("close", HookPoint::SessionClose, true, 5_000)
                .unwrap(),
            invoke: Arc::new(move |_| {
                let barrier = Arc::clone(&hook_barrier);
                Box::pin(async move {
                    barrier.wait().await;
                    Ok(HookOutcome::Suggest {
                        text: "session cleanup".into(),
                    })
                })
            }),
        };
        let lifecycle = Arc::new(
            SessionLifecycle::new(vec![hook], sync_channel(0).0)
                .unwrap()
                .with_reports(tx),
        );
        lifecycle.bind_runtime(runtime.handle());
        lifecycle.observe_close(session.clone());
        assert!(rx.try_recv().is_err(), "close review must run detached");
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                .await
                .expect("release close hook");
        });
        let (target, point, resolution) = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if let Ok(report) = rx.try_recv() {
                        break report;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("close report arrives")
        });
        assert_eq!((target, point), (session, HookPoint::SessionClose));
        assert_eq!(resolution.combine(HostGate::Proceed), HostGate::Proceed);
        assert_eq!(resolution.suggestions[0].text(), "session cleanup");
    }

    #[test]
    fn admission_reports_preserve_suggestions_without_blocking_required_denials() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let session = SessionId::new("candidate").unwrap();
        let point = HookPoint::BeforeSessionCreate;
        let hooks = vec![
            SessionHook {
                registration: HookRegistration::with_default_timeout("hint", point, false).unwrap(),
                invoke: Arc::new(|_| {
                    Box::pin(async {
                        Ok(HookOutcome::Suggest {
                            text: "review project".into(),
                        })
                    })
                }),
            },
            SessionHook {
                registration: HookRegistration::with_default_timeout(
                    "gate",
                    HookPoint::BeforeSessionRestore,
                    true,
                )
                .unwrap(),
                invoke: Arc::new(|_| Box::pin(async { Err(HookFailure::Disconnected) })),
            },
        ];
        let (tx, rx) = sync_channel(1);
        let lifecycle = SessionLifecycle::new(hooks, sync_channel(0).0)
            .unwrap()
            .with_reports(tx);
        assert!(lifecycle.check(runtime.handle(), &session, false).is_ok());
        let (target, at, report) = rx.try_recv().unwrap();
        assert_eq!((&target, at), (&session, point));
        assert_eq!(report.suggestions[0].text(), "review project");
        for _ in 0..2 {
            assert!(lifecycle.check(runtime.handle(), &session, true).is_err());
        }
        let (target, at, report) = rx.try_recv().unwrap();
        assert_eq!((target, at), (session, HookPoint::BeforeSessionRestore));
        assert_eq!(
            report.diagnostics,
            [HookDiagnostic::HookFailed { required: true }]
        );
        assert_eq!(lifecycle.lost_notices(), 0);
    }
}
