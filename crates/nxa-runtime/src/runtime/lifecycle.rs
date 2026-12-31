//! Trusted host adapters project these inputs; peers never receive raw calls.
use super::*;
use nxa_core::hooks::{
    HookFailure, HookOutcome, HookRegistration, HostGate, MAX_HOOKS_PER_POINT, resolve_hooks,
};

pub type HookFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<HookOutcome, HookFailure>> + Send>>;
/// Bounded review facts. No provider output, decision credential or tool
/// content is passed to a reviewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookReview {
    Entry,
    Model {
        validated: bool,
        failed: bool,
    },
    Turn {
        requests_tools: bool,
    },
    Approval {
        allowed: bool,
    },
    Tool {
        status: ExecutionStatus,
        effect: EffectState,
        evidence: Evidence,
    },
    Task(RunOutcome),
}

pub type HookCallback =
    dyn Fn(&SessionId, &RunId, Option<&ToolCall>, HookReview) -> HookFuture + Send + Sync;

/// Host-only proposal diagnostics. Never use these as an approval channel.
pub struct HookReport {
    pub run: RunId,
    pub point: HookPoint,
    pub gate: nxa_core::hooks::HookGate,
    pub suggestions: Vec<nxa_core::hooks::HookSuggestion>,
    pub diagnostics: Vec<nxa_core::hooks::HookDiagnostic>,
}

/// Host-owned metadata and callback. Dropping a future withdraws the request.
#[derive(Clone)]
pub struct RunHook {
    pub registration: HookRegistration,
    pub invoke: Arc<HookCallback>,
}

impl Runtime {
    /// Best-effort diagnostics. A full or disconnected channel cannot hold
    /// up a gate, affect its resolution or block cancellation.
    pub fn with_hook_reports(mut self, reports: std::sync::mpsc::SyncSender<HookReport>) -> Self {
        self.hook_reports = Some(reports);
        self
    }

    /// Freeze the registry on this submission handle. Cleanup hooks are
    /// accepted but run on detached bounded tasks; a peer cannot delay
    /// resource release or terminal delivery by withholding a reply.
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
                    | HookPoint::BeforeApprovalRequest
                    | HookPoint::AfterApprovalDecision
                    | HookPoint::BeforeTask
                    | HookPoint::AfterTaskResult
                    | HookPoint::AfterToolExecution
                    | HookPoint::BeforeRunCompletion
                    | HookPoint::BeforeContextCompaction
                    | HookPoint::RunCleanup
                    | HookPoint::ToolCleanup
            ) || hooks[..index]
                .iter()
                .filter(|other| other.registration.point() == point)
                .count()
                >= MAX_HOOKS_PER_POINT
                || hooks[..index]
                    .iter()
                    .any(|other| other.registration.id() == hook.registration.id())
            {
                return Err(runtime_error(
                    ErrorCategory::InvalidInput,
                    "invalid run hook registration",
                ));
            }
        }
        let (task, run): (Vec<_>, Vec<_>) = hooks.into_iter().partition(|hook| {
            matches!(
                hook.registration.point(),
                HookPoint::BeforeTask | HookPoint::AfterTaskResult
            )
        });
        self.task_hooks = task.into();
        self.hooks = run.into();
        Ok(self)
    }

    pub(crate) fn reviews_task_result(&self) -> bool {
        self.hooks
            .iter()
            .any(|hook| hook.registration.point() == HookPoint::AfterTaskResult)
    }

    pub(super) async fn gate(
        &self,
        run: &RunId,
        point: HookPoint,
        call: Option<&ToolCall>,
    ) -> Result<bool, Terminal> {
        self.review(run, point, call, HookReview::Entry).await
    }

    pub(super) async fn review(
        &self,
        run: &RunId,
        point: HookPoint,
        call: Option<&ToolCall>,
        review: HookReview,
    ) -> Result<bool, Terminal> {
        if !self.authorized() {
            return Err(Terminal::refused());
        }
        if !self
            .hooks
            .iter()
            .any(|hook| hook.registration.point() == point)
        {
            return Ok(false);
        }
        Box::pin(self.run_gate(run, point, call, review)).await
    }

    /// Cleanup and close reviews never extend the run or delay cleanup.
    /// Run them on a detached task with each hook's bounded timeout; only the
    /// trusted host report channel observes their proposals and diagnostics.
    pub(super) fn observe_cleanup(
        &self,
        session: &SessionId,
        run: &RunId,
        point: HookPoint,
        call: Option<&ToolCall>,
        review: HookReview,
    ) {
        if !point.is_cleanup() {
            return;
        }
        let hooks: Vec<RunHook> = self
            .hooks
            .iter()
            .filter(|hook| hook.registration.point() == point)
            .cloned()
            .collect();
        if hooks.is_empty() {
            return;
        }
        let session = session.clone();
        let run = run.clone();
        let call = call.cloned();
        let reports = self.hook_reports.clone();
        tokio::spawn(async move {
            let mut replies = Vec::with_capacity(hooks.len());
            for hook in hooks {
                let timeout = Duration::from_millis(hook.registration.timeout_ms());
                let outcome = tokio::time::timeout(
                    timeout,
                    (hook.invoke)(&session, &run, call.as_ref(), review),
                )
                .await
                .unwrap_or(Err(HookFailure::Timeout));
                replies.push(hook.registration.reply(outcome));
            }
            let resolution = resolve_hooks(point, &replies, &mut Default::default());
            if let Some(reports) = reports {
                let _ = reports.try_send(HookReport {
                    run,
                    point,
                    gate: resolution.gate,
                    suggestions: resolution.suggestions,
                    diagnostics: resolution.diagnostics,
                });
            }
        });
    }

    // Keep the callback state out of each suspended driver state. The common
    // no-hook path above needs neither a heap allocation nor a state lock.
    async fn run_gate(
        &self,
        run: &RunId,
        point: HookPoint,
        call: Option<&ToolCall>,
        review: HookReview,
    ) -> Result<bool, Terminal> {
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
            if !self.authorized() {
                return Err(Terminal::refused());
            }
            if StdInstant::now() >= end {
                return Err(Terminal::limit("run duration exhausted"));
            }
            let deadline =
                end.min(StdInstant::now() + Duration::from_millis(hook.registration.timeout_ms()));
            let mut reply = (hook.invoke)(&session, run, call, review);
            let outcome = loop {
                if token.is_cancelled() {
                    return Err(Terminal::cancelled());
                }
                if !self.authorized() {
                    return Err(Terminal::refused());
                }
                if StdInstant::now() >= deadline {
                    break Err(HookFailure::Timeout);
                }
                tokio::select! {
                    result = &mut reply => break if StdInstant::now() < deadline { result } else { Err(HookFailure::Timeout) },
                    () = wake.notified() => {}
                    () = tokio::time::sleep(deadline.saturating_duration_since(StdInstant::now()).min(APPROVAL_REVOCATION_CHECK)) => {}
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
        if !self.authorized() {
            return Err(Terminal::refused());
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
        active.hook_turns += resolution.continuation_turns;
        drop(state);
        let gate = resolution.combine(HostGate::Proceed);
        if let Some(reports) = &self.hook_reports {
            let _ = reports.try_send(HookReport {
                run: run.clone(),
                point,
                gate: resolution.gate,
                suggestions: resolution.suggestions,
                diagnostics: resolution.diagnostics,
            });
        }
        for item in &resolution.contributions {
            if token.is_cancelled() || !self.authorized() {
                return Err(Terminal::refused());
            }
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
        match gate {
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
