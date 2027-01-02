use super::*;

impl Runtime {
    /// Approves a live approval without changing its bound arguments.
    /// Duplicates and stale identities never dispatch again; the decided
    /// grant leaves the pending set immediately.
    pub async fn approve(&self, command: ApproveCommand) -> CommandResponse {
        self.resolve_grant(
            command.request,
            command.run,
            command.call,
            command.approval,
            ApprovalDecision::Once,
        )
        .await
    }
    pub async fn approve_session_directory(&self, command: ApproveCommand) -> CommandResponse {
        self.resolve_grant(
            command.request,
            command.run,
            command.call,
            command.approval,
            ApprovalDecision::SessionDirectory,
        )
        .await
    }
    pub async fn approve_run_tool(&self, command: ApproveCommand) -> CommandResponse {
        self.resolve_grant(
            command.request,
            command.run,
            command.call,
            command.approval,
            ApprovalDecision::RunTool,
        )
        .await
    }
    pub async fn approve_session_tool(&self, command: ApproveCommand) -> CommandResponse {
        self.resolve_grant(
            command.request,
            command.run,
            command.call,
            command.approval,
            ApprovalDecision::SessionTool,
        )
        .await
    }
    /// Refuses a live approval without executing its call.
    pub async fn deny(&self, command: DenyCommand) -> CommandResponse {
        self.resolve_grant(
            command.request,
            command.run,
            command.call,
            command.approval,
            ApprovalDecision::Deny,
        )
        .await
    }
    pub(super) async fn resolve_grant(
        &self,
        request: RequestId,
        run: RunId,
        call: CallId,
        approval: ApprovalId,
        decision: ApprovalDecision,
    ) -> CommandResponse {
        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return self.stale_or_finalized(&state, &request, &run);
        };
        if active.run != run {
            return self.stale_or_finalized(&state, &request, &run);
        }
        if active.cancelled
            || active.token.is_cancelled()
            || active.terminal.is_some()
            || StdInstant::now() >= active.deadline
        {
            return CommandResponse::new(request, CommandReply::StaleOrUnknownTarget, Some(run));
        }
        let now = active.started.elapsed();
        let Some(pending) = active.pending.get(&approval) else {
            return CommandResponse::new(request, CommandReply::StaleOrUnknownTarget, Some(run));
        };
        if active.authority.as_ref().is_some_and(|live| !live())
            || pending.binding.run() != &run
            || pending.binding.call() != &call
            || pending.binding.is_expired(now)
            || self.shared.tools[pending.binding.tool().name()]
                .port
                .availability()
                == ToolAvailability::Revoked
        {
            return CommandResponse::new(request, CommandReply::StaleOrUnknownTarget, Some(run));
        }
        if matches!(
            decision,
            ApprovalDecision::SessionDirectory
                | ApprovalDecision::RunTool
                | ApprovalDecision::SessionTool
        ) {
            if active.authority.is_some()
                || active.cancelled
                || active.token.is_cancelled()
                || active.read_only
                || StdInstant::now() >= active.deadline
            {
                return CommandResponse::new(
                    request,
                    CommandReply::StaleOrUnknownTarget,
                    Some(run),
                );
            }
            if !active.current.as_ref().is_some_and(|current| {
                current.call.call() == &call
                    && pending
                        .binding
                        .check_valid_for_dispatch(
                            current.call.run(),
                            current.call.call(),
                            current.call.tool(),
                            current.call.args(),
                            self.shared.policy.revision(),
                            now,
                        )
                        .is_ok()
                    && self
                        .shared
                        .policy
                        .approval_scope(&current.call)
                        .as_ref()
                        .ok()
                        == Some(pending.binding.scope())
            }) {
                return CommandResponse::new(
                    request,
                    CommandReply::StaleOrUnknownTarget,
                    Some(run),
                );
            }
        }
        if matches!(
            decision,
            ApprovalDecision::RunTool | ApprovalDecision::SessionTool
        ) {
            let tool = pending.binding.tool();
            if !pending.run_tool || !self.shared.tools[tool.name()].port.allows_run_approval() {
                return CommandResponse::new(request, CommandReply::Rejected, Some(run));
            }
            let scope = pending.binding.scope().clone();
            if decision == ApprovalDecision::RunTool {
                active.run_tool_grants.insert(tool.clone(), scope);
            } else {
                let mut grants = self
                    .shared
                    .session_tool_grants
                    .lock()
                    .expect("session tool permissions lock");
                if !grants.contains_key(&active.session) && grants.len() >= 128 {
                    return CommandResponse::new(request, CommandReply::Rejected, Some(run));
                }
                grants
                    .entry(active.session.clone())
                    .or_default()
                    .insert(tool.clone(), scope);
            }
        }
        if decision == ApprovalDecision::SessionDirectory {
            let directory = active
                .current
                .as_ref()
                .and_then(|current| self.shared.policy.approval_directory(&current.call).ok())
                .flatten();
            let Some(directory) = directory else {
                return CommandResponse::new(
                    request,
                    CommandReply::StaleOrUnknownTarget,
                    Some(run),
                );
            };
            if pending.directory.as_ref() != Some(&directory) {
                return CommandResponse::new(
                    request,
                    CommandReply::StaleOrUnknownTarget,
                    Some(run),
                );
            }
            let mut sessions = self
                .shared
                .session_directories
                .lock()
                .expect("session permissions lock");
            if !sessions.contains_key(&active.session) && sessions.len() >= 128 {
                return CommandResponse::new(request, CommandReply::Rejected, Some(run));
            }
            let directories = sessions.entry(active.session.clone()).or_default();
            if !directories.contains(&directory) {
                if directories.len() >= 64 {
                    return CommandResponse::new(request, CommandReply::Rejected, Some(run));
                }
                directories.push(directory);
            }
        }
        active.pending.remove(&approval);
        active
            .decided
            .insert(approval, decision != ApprovalDecision::Deny);
        active.wake.notify_one();
        CommandResponse::new(request, CommandReply::Accepted, Some(run))
    }
}
