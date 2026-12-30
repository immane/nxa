//! Trusted host adapters project these inputs; peers never receive raw calls.
use super::*;
use nxa_core::hooks::{
    HookFailure, HookOutcome, HookRegistration, HostGate, MAX_HOOKS_PER_POINT, resolve_hooks,
};

pub type HookFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<HookOutcome, HookFailure>> + Send>>;
pub type HookCallback = dyn Fn(&SessionId, &RunId, Option<&ToolCall>) -> HookFuture + Send + Sync;

/// Host-owned metadata and callback. Dropping a future withdraws the request.
#[derive(Clone)]
pub struct RunHook {
    pub registration: HookRegistration,
    pub invoke: Arc<HookCallback>,
}

impl Runtime {
    /// Freeze the registry on this submission handle. Cleanup uses the event
    /// sink; a peer cannot delay resource release by withholding a reply.
    pub fn with_run_hooks(mut self, hooks: Vec<RunHook>) -> Result<Self, AgentError> {
        for (index, hook) in hooks.iter().enumerate() {
            let point = hook.registration.point();
            if !matches!(
                point,
                HookPoint::BeforeRun
                    | HookPoint::BeforeTurn
                    | HookPoint::AfterTurnResult
                    | HookPoint::BeforeContextAssembly
                    | HookPoint::BeforeModelRequest
                    | HookPoint::AfterModelResponse
                    | HookPoint::BeforeToolExecution
                    | HookPoint::BeforeFileMutation
                    | HookPoint::AfterToolExecution
                    | HookPoint::BeforeRunCompletion
                    | HookPoint::BeforeContextCompaction
            ) || hooks[..index]
                .iter()
                .filter(|other| other.registration.point() == point)
                .count()
                >= MAX_HOOKS_PER_POINT
                || hooks[..index].iter().any(|other| {
                    other.registration.point() == point
                        && other.registration.id() == hook.registration.id()
                })
            {
                return Err(runtime_error(
                    ErrorCategory::InvalidInput,
                    "invalid run hook registration",
                ));
            }
        }
        self.hooks = hooks.into();
        Ok(self)
    }

    pub(super) async fn gate(
        &self,
        run: &RunId,
        point: HookPoint,
        call: Option<&ToolCall>,
    ) -> Result<bool, Terminal> {
        if !self
            .hooks
            .iter()
            .any(|hook| hook.registration.point() == point)
        {
            return Ok(false);
        }
        let (session, wake, token, end) = {
            let state = self.shared.state.lock().await;
            let active = state
                .active
                .as_ref()
                .filter(|a| &a.run == run)
                .ok_or_else(Terminal::cancelled)?;
            (
                active.session.clone(),
                active.wake.clone(),
                active.token.clone(),
                active.deadline,
            )
        };
        let mut replies = Vec::new();
        for hook in self.hooks.iter() {
            if hook.registration.point() != point {
                continue;
            }
            if token.is_cancelled() {
                return Err(Terminal::cancelled());
            }
            let deadline =
                end.min(StdInstant::now() + Duration::from_millis(hook.registration.timeout_ms()));
            let mut reply = (hook.invoke)(&session, run, call);
            let outcome = loop {
                if token.is_cancelled() {
                    return Err(Terminal::cancelled());
                }
                if StdInstant::now() >= deadline {
                    break Err(HookFailure::Timeout);
                }
                tokio::select! {
                    result = &mut reply => break if StdInstant::now() < deadline { result } else { Err(HookFailure::Timeout) },
                    () = wake.notified() => {}
                    () = tokio::time::sleep(deadline.saturating_duration_since(StdInstant::now())) => {}
                }
            };
            // Data requires the separately authorized context port.
            let outcome = match outcome {
                Ok(HookOutcome::Contribute { .. }) if self.context_source.is_none() => {
                    Err(HookFailure::Invalid)
                }
                other => other,
            };
            replies.push(hook.registration.reply(outcome));
        }
        if token.is_cancelled() {
            return Err(Terminal::cancelled());
        }
        if StdInstant::now() >= end {
            return Err(Terminal::limit("run duration exhausted"));
        }
        let mut state = self.shared.state.lock().await;
        let active = state
            .active
            .as_mut()
            .filter(|a| &a.run == run && !a.cancelled)
            .ok_or_else(Terminal::cancelled)?;
        let resolution = resolve_hooks(point, &replies, &mut active.hook_budget);
        for item in &resolution.contributions {
            if !self
                .context_source
                .as_ref()
                .is_some_and(|source| source.contribute(&session, run, item.hook_id(), item.text()))
                && replies
                    .iter()
                    .any(|reply| reply.hook().id() == item.hook_id() && reply.hook().required())
            {
                return Err(Terminal::refused());
            }
        }
        active.hook_turns += resolution.continuation_turns;
        match resolution.combine(HostGate::Proceed) {
            HostGate::Proceed => Ok(false),
            HostGate::RequireApproval
                if call.is_some()
                    && matches!(
                        point,
                        HookPoint::BeforeToolExecution | HookPoint::BeforeFileMutation
                    ) =>
            {
                Ok(true)
            }
            _ => Err(Terminal::refused()),
        }
    }
}
