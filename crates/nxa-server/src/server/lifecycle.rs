//! Trusted host boundary. Never forward session identities to an unscoped peer.
use super::{Server, SessionError};
use nxa_core::SessionId;
use nxa_core::hooks::{
    HookFailure, HookPoint, HookRegistration, HostGate, MAX_HOOKS_PER_POINT, resolve_hooks,
};
use nxa_runtime::runtime::HookFuture;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc::SyncSender};
use std::time::Duration;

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
                HookPoint::BeforeSessionCreate | HookPoint::BeforeSessionRestore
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
            lost: AtomicU64::new(0),
        })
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
        if resolution.combine(HostGate::Proceed) != HostGate::Proceed {
            return Err(SessionError::new(403, "session admission refused"));
        }
        Ok(())
    }
}

impl Server {
    pub fn set_session_lifecycle(&mut self, lifecycle: Arc<SessionLifecycle>) {
        self.lifecycle = Some(lifecycle);
    }
}
