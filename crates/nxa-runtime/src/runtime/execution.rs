use super::*;

impl Runtime {
    pub(super) async fn on_awaiting(&self, run: &RunId) -> Result<RunState, Terminal> {
        enum Wake {
            Forced,
            Cancelled,
            Deadline,
            Unavailable(&'static str),
            Decision(bool),
            Wait(Duration),
            NoCurrent,
        }
        loop {
            let wake = {
                let state = self.shared.state.lock().await;
                let Some(active) = state.active.as_ref() else {
                    return Err(Terminal::cancelled());
                };
                if &active.run != run {
                    return Err(Terminal::cancelled());
                }
                if active.terminal.is_some() {
                    Wake::Forced
                } else if active.delivery_closed || active.cancelled || active.token.is_cancelled()
                {
                    Wake::Cancelled
                } else if StdInstant::now() >= active.deadline {
                    Wake::Deadline
                } else if active.current.is_none() {
                    Wake::NoCurrent
                } else if active
                    .current
                    .as_ref()
                    .is_some_and(|current| current.binding.is_none())
                {
                    return Ok(RunState::ExecutingTool);
                } else {
                    let binding = active
                        .current
                        .as_ref()
                        .and_then(|current| current.binding.as_ref())
                        .expect("binding checked above");
                    let approval = binding.approval().clone();
                    let now_elapsed = active.started.elapsed();
                    let availability = self.shared.tools[binding.tool().name()].port.availability();
                    if availability == ToolAvailability::Revoked {
                        Wake::Unavailable("tool registration was revoked")
                    } else if binding.is_expired(now_elapsed) {
                        Wake::Unavailable("approval expired")
                    } else if let Some(decision) = active.decided.get(&approval) {
                        Wake::Decision(*decision)
                    } else {
                        let run_remaining =
                            active.deadline.saturating_duration_since(StdInstant::now());
                        let approval_remaining =
                            binding.expires_at_elapsed().saturating_sub(now_elapsed);
                        let remaining = run_remaining.min(approval_remaining);
                        Wake::Wait(if availability == ToolAvailability::Revocable {
                            remaining.min(APPROVAL_REVOCATION_CHECK)
                        } else {
                            remaining
                        })
                    }
                }
            };
            match wake {
                Wake::Forced => return Ok(RunState::Finished),
                Wake::NoCurrent => return Ok(RunState::ValidatingTools),
                Wake::Wait(wait_for) => {
                    let wake = {
                        let state = self.shared.state.lock().await;
                        state
                            .active
                            .as_ref()
                            .filter(|active| &active.run == run)
                            .map(|active| active.wake.clone())
                    };
                    let Some(wake) = wake else {
                        return Err(Terminal::cancelled());
                    };
                    if wait_for.is_zero() {
                        continue;
                    }
                    tokio::select! {
                        () = wake.notified() => {}
                        () = tokio::time::sleep(wait_for) => {}
                    }
                }
                Wake::Cancelled => {
                    let mut state = self.shared.state.lock().await;
                    if let Some(active) = state.active.as_mut()
                        && &active.run == run
                    {
                        let disconnected = active.delivery_closed;
                        abandon_pending(active);
                        let call = current_call_id(active);
                        if let Some(call) = call {
                            active.outcome_slot = Some((
                                call,
                                if disconnected {
                                    denied_outcome("approval consumer disconnected")
                                } else {
                                    cancelled_outcome("run cancelled while awaiting approval")
                                },
                            ));
                        }
                        active.force_terminal = Some(RunOutcome::Cancelled);
                    }
                    return Ok(RunState::RecordingResult);
                }
                Wake::Deadline => {
                    let mut state = self.shared.state.lock().await;
                    if let Some(active) = state.active.as_mut()
                        && &active.run == run
                    {
                        abandon_pending(active);
                        let call = current_call_id(active);
                        if let Some(call) = call {
                            active.outcome_slot = Some((
                                call,
                                timeout_outcome("run deadline passed while awaiting approval"),
                            ));
                        }
                        active.force_terminal = Some(RunOutcome::LimitReached);
                    }
                    return Ok(RunState::RecordingResult);
                }
                Wake::Unavailable(reason) => {
                    let mut state = self.shared.state.lock().await;
                    if let Some(active) = state.active.as_mut()
                        && &active.run == run
                    {
                        let approval = active
                            .current
                            .as_ref()
                            .and_then(|current| current.binding.as_ref())
                            .map(|binding| binding.approval().clone());
                        if let Some(approval) = approval {
                            active.pending.remove(&approval);
                            active.decided.remove(&approval);
                        }
                        let call = current_call_id(active);
                        if let Some(call) = call {
                            active.outcome_slot = Some((call, denied_outcome(reason)));
                        }
                    }
                    return Ok(RunState::RecordingResult);
                }
                Wake::Decision(decision) => {
                    if self
                        .hooks
                        .iter()
                        .any(|h| h.registration.point() == HookPoint::AfterApprovalDecision)
                    {
                        let call = self
                            .shared
                            .state
                            .lock()
                            .await
                            .active
                            .as_ref()
                            .filter(|a| &a.run == run)
                            .and_then(|a| a.current.as_ref())
                            .map(|c| c.call.clone())
                            .ok_or_else(Terminal::cancelled)?;
                        self.review(
                            run,
                            HookPoint::AfterApprovalDecision,
                            Some(&call),
                            HookReview::Approval { allowed: decision },
                        )
                        .await?;
                    }
                    let mut state = self.shared.state.lock().await;
                    if let Some(active) = state.active.as_mut()
                        && &active.run == run
                    {
                        let approval = active
                            .current
                            .as_ref()
                            .and_then(|current| current.binding.as_ref())
                            .map(|binding| binding.approval().clone());
                        if let Some(approval) = approval {
                            active.decided.remove(&approval);
                        }
                        if !decision {
                            let call = current_call_id(active);
                            if let Some(call) = call {
                                active.outcome_slot =
                                    Some((call, denied_outcome("approval refused")));
                            }
                        }
                    }
                    if decision {
                        return Ok(RunState::ExecutingTool);
                    }
                    return Ok(RunState::RecordingResult);
                }
            }
        }
    }
    pub(super) async fn on_executing(&self, run: &RunId) -> Result<RunState, Terminal> {
        let setup = {
            let mut state = self.shared.state.lock().await;
            if !self.authorized() {
                return Err(Terminal::refused());
            }
            let Some(active) = state.active.as_mut() else {
                return Err(Terminal::cancelled());
            };
            if &active.run != run {
                return Err(Terminal::cancelled());
            }
            let Some(current) = active.current.as_ref() else {
                return Ok(RunState::ValidatingTools);
            };
            let call = current.call.clone();
            let Some(registered) = self.shared.tools.get(call.tool().name()) else {
                active.outcome_slot = Some((call.call().clone(), denied_outcome("unknown tool")));
                return Ok(RunState::RecordingResult);
            };
            if !registered.spec.id().is_compatible_with(call.tool()) {
                active.outcome_slot =
                    Some((call.call().clone(), denied_outcome("tool revision changed")));
                return Ok(RunState::RecordingResult);
            }
            if registered.port.availability() == ToolAvailability::Revoked {
                active.outcome_slot = Some((
                    call.call().clone(),
                    denied_outcome("tool registration was revoked"),
                ));
                return Ok(RunState::RecordingResult);
            }
            if active.cancelled || active.token.is_cancelled() {
                active.outcome_slot = Some((
                    call.call().clone(),
                    cancelled_outcome("cancelled before dispatch"),
                ));
                active.force_terminal = Some(RunOutcome::Cancelled);
                return Ok(RunState::RecordingResult);
            }
            let now = StdInstant::now();
            if now >= active.deadline {
                active.outcome_slot = Some((
                    call.call().clone(),
                    timeout_outcome("run deadline passed before dispatch"),
                ));
                active.force_terminal = Some(RunOutcome::LimitReached);
                return Ok(RunState::RecordingResult);
            }
            if registered.port.backend_state() == BackendState::Unavailable {
                active.outcome_slot = Some((
                    call.call().clone(),
                    unavailable_outcome("tool backend is unavailable; call was not dispatched"),
                ));
                active.force_terminal = Some(RunOutcome::Failed);
                active.terminal_error = Some(runtime_error(
                    ErrorCategory::ToolFailure,
                    "tool backend is unavailable; run stopped before dispatch",
                ));
                return Ok(RunState::RecordingResult);
            }
            let now_elapsed = active.started.elapsed();
            if let Some(binding) = current.binding.as_ref()
                && binding
                    .check_valid_for_dispatch(
                        call.run(),
                        call.call(),
                        call.tool(),
                        call.args(),
                        self.shared.policy.revision(),
                        now_elapsed,
                    )
                    .is_err()
            {
                active.outcome_slot = Some((
                    call.call().clone(),
                    denied_outcome("approval binding mismatch"),
                ));
                return Ok(RunState::RecordingResult);
            }
            let scope = match current.binding.as_ref() {
                Some(binding) => binding.scope().clone(),
                None => match self.shared.policy.authorize_with_directories(
                    &call,
                    self.shared
                        .session_directories
                        .lock()
                        .expect("session permissions lock")
                        .get(&active.session)
                        .filter(|_| self.decision_provider.is_none() && self.authority.is_none())
                        .map_or(&[], Vec::as_slice),
                    registered.access,
                ) {
                    Ok(scope) => scope,
                    Err(_) => {
                        active.outcome_slot = Some((
                            call.call().clone(),
                            denied_outcome("policy no longer authorizes dispatch"),
                        ));
                        return Ok(RunState::RecordingResult);
                    }
                },
            };
            if (self.shared.policy.is_development() || self.shared.policy.is_container())
                && self.shared.policy.approval_scope(&call).as_ref().ok() != Some(&scope)
            {
                active.outcome_slot = Some((
                    call.call().clone(),
                    denied_outcome("filesystem target changed after authorization"),
                ));
                return Ok(RunState::RecordingResult);
            }
            let Some(scope) = registered.port.bind_dispatch_scope(scope) else {
                active.outcome_slot = Some((
                    call.call().clone(),
                    denied_outcome("tool environment is unavailable for dispatch"),
                ));
                return Ok(RunState::RecordingResult);
            };
            let tool_deadline = now
                .checked_add(self.shared.limits.per_tool_timeout)
                .map_or(active.deadline, |candidate| candidate.min(active.deadline));
            let context = ToolContext::new(
                self.shared.effective_output_budget,
                tool_deadline.saturating_duration_since(active.started),
                false,
                scope.clone(),
            )
            .map_err(|_| Terminal::failed_internal("tool context is invalid"))?
            .with_control(active.token.clone(), tool_deadline)
            .with_source_scope(active.session.clone(), active.run.clone());
            let intent = ToolIntentRecord {
                run: call.run().clone(),
                call: call.call().clone(),
                tool: call.tool().clone(),
                args: call.args().clone(),
                scope,
            };
            let tool = registered.port.clone();
            let wake = active.wake.clone();
            let token = active.token.clone();
            let delegated = self
                .decision_provider
                .as_ref()
                .zip(current.binding.as_ref())
                .map(|(provider, binding)| {
                    let deadline = (active.started + binding.expires_at_elapsed())
                        .min(tool_deadline)
                        .min(StdInstant::now() + Duration::from_secs(30));
                    (provider, binding.clone(), registered.access, deadline)
                });
            (
                active.session.clone(),
                call,
                tool,
                context,
                tool_deadline,
                active.deadline,
                wake,
                token,
                intent,
                delegated,
            )
        };
        let (
            session,
            call,
            tool,
            context,
            tool_deadline,
            run_deadline,
            wake,
            token,
            intent,
            delegated,
        ) = setup;
        let call_id = call.call().clone();
        let mut permit = None;
        if let Some((provider, binding, access, deadline)) = delegated {
            self.gate(run, HookPoint::BeforeApprovalRequest, Some(&call))
                .await?;
            if !self.authorized() || token.is_cancelled() || StdInstant::now() >= deadline {
                return Err(Terminal::refused());
            }
            let mut answer = provider.request_for_dispatch(&session, &binding, access, deadline);
            let allowed = loop {
                if token.is_cancelled()
                    || !self.authorized()
                    || StdInstant::now() >= deadline
                    || tool.availability() == ToolAvailability::Revoked
                {
                    break None;
                }
                tokio::select! {
                    reply = &mut answer => break reply,
                    () = wake.notified() => {}
                    () = tokio::time::sleep(deadline.saturating_duration_since(StdInstant::now()).min(APPROVAL_REVOCATION_CHECK)) => {}
                }
            };
            drop(answer);
            self.review(
                run,
                HookPoint::AfterApprovalDecision,
                Some(&call),
                HookReview::Approval {
                    allowed: allowed.is_some(),
                },
            )
            .await?;
            match allowed {
                Some(check) if !token.is_cancelled() && StdInstant::now() < deadline => {
                    permit = Some((deadline, check));
                }
                _ => {
                    let mut state = self.shared.state.lock().await;
                    let active = state
                        .active
                        .as_mut()
                        .filter(|a| &a.run == run)
                        .ok_or_else(Terminal::cancelled)?;
                    active.outcome_slot = Some((
                        call_id,
                        denied_outcome("delegated approval denied or unavailable"),
                    ));
                    return Ok(RunState::RecordingResult);
                }
            }
        }
        if !self.authorized() {
            return Err(Terminal::refused());
        }
        if let Err(error) = self
            .persist_write(&session, run, StoreWrite::Intent(intent.clone()))
            .await
        {
            let mut state = self.shared.state.lock().await;
            if let Some(active) = state.active.as_mut()
                && &active.run == run
            {
                active.persistence_error = Some(error.clone());
                if active.terminal.is_none() {
                    active.terminal = Some(RunOutcome::Failed);
                    active.terminal_error = Some(error);
                }
                active.outcome_slot = Some((
                    call_id,
                    ToolOutcome::new(
                        ExecutionStatus::Failed,
                        EffectState::NotStarted,
                        Evidence::HostObserved,
                        "tool intent could not be persisted",
                        false,
                    )
                    .expect("bounded not-started persistence outcome builds"),
                ));
                return Ok(RunState::RecordingResult);
            }
            return Err(Terminal::cancelled());
        }

        // Persistence may block long enough for cancellation, deadline, or a
        // scoped approval to change. Revalidate all dispatch authority after
        // the durable intent and immediately before marking the call started.
        {
            let mut state = self.shared.state.lock().await;
            let worker_quarantined = !state.quarantine.is_empty();
            let Some(active) = state.active.as_mut() else {
                return Err(Terminal::cancelled());
            };
            if &active.run != run {
                return Err(Terminal::cancelled());
            }
            if active.cancelled || active.token.is_cancelled() {
                active.outcome_slot =
                    Some((call_id, cancelled_outcome("cancelled before dispatch")));
                active.force_terminal = Some(RunOutcome::Cancelled);
                return Ok(RunState::RecordingResult);
            }
            if StdInstant::now() >= active.deadline {
                active.outcome_slot = Some((
                    call_id,
                    timeout_outcome("run deadline passed before dispatch"),
                ));
                active.force_terminal = Some(RunOutcome::LimitReached);
                return Ok(RunState::RecordingResult);
            }
            if StdInstant::now() >= tool_deadline {
                active.outcome_slot = Some((
                    call_id,
                    ToolOutcome::new(
                        ExecutionStatus::TimedOut,
                        EffectState::NotStarted,
                        Evidence::HostObserved,
                        "tool deadline passed before dispatch",
                        false,
                    )
                    .expect("bounded not-started timeout outcome builds"),
                ));
                return Ok(RunState::RecordingResult);
            }
            if worker_quarantined {
                active.outcome_slot = Some((
                    call_id,
                    denied_outcome(
                        "tool dispatch unavailable while a previous worker remains quarantined; termination and effects are unconfirmed; do not retry the previous operation",
                    ),
                ));
                return Ok(RunState::RecordingResult);
            }
        }
        #[cfg(test)]
        let probe = self
            .shared
            .dispatch_probe
            .lock()
            .unwrap()
            .clone()
            .map(|sender| (sender, call.run().clone(), call.call().clone()));
        #[cfg(test)]
        let submitted = probe.as_ref().map(|_| StdInstant::now());
        let driver = self.clone();
        let mut handle = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some((sender, run, call_id)) = probe {
                let entered = StdInstant::now();
                let _ = sender.send((run, call_id, submitted.unwrap(), entered));
            }
            // Queueing a worker is not authority to execute.
            let backend = tool.backend_state();
            let refused = || {
                (
                    denied_outcome("dispatch authority changed during persistence"),
                    backend,
                )
            };
            {
                let mut state = driver.shared.state.blocking_lock();
                let Some(active) = state.active.as_mut().filter(|a| {
                    &a.run == call.run()
                        && !a.cancelled
                        && a.terminal.is_none()
                        && a.outcome_slot.is_none()
                }) else {
                    return refused();
                };
                let Some(current) = active.current.as_ref() else {
                    return refused();
                };
                let authorization = if let Some(binding) = current.binding.as_ref() {
                    binding
                        .check_valid_for_dispatch(
                            call.run(),
                            call.call(),
                            call.tool(),
                            call.args(),
                            driver.shared.policy.revision(),
                            active.started.elapsed(),
                        )
                        .ok()
                        .map(|()| binding.scope().clone())
                } else {
                    let Some(registered) = driver.shared.tools.get(call.tool().name()) else {
                        return refused();
                    };
                    driver
                        .shared
                        .policy
                        .authorize_with_directories(
                            &call,
                            driver
                                .shared
                                .session_directories
                                .lock()
                                .expect("session permissions lock")
                                .get(&active.session)
                                .filter(|_| {
                                    driver.decision_provider.is_none() && driver.authority.is_none()
                                })
                                .map_or(&[], Vec::as_slice),
                            registered.access,
                        )
                        .ok()
                };
                let authorization = authorization.and_then(|scope| {
                    driver
                        .shared
                        .tools
                        .get(call.tool().name())?
                        .port
                        .bind_dispatch_scope(scope)
                });
                if backend == BackendState::Unavailable
                    || current.call != call
                    || current.dispatched
                    || authorization.as_ref() != Some(&intent.scope)
                    || (current.binding.is_some()
                        && (driver.shared.policy.is_development()
                            || driver.shared.policy.is_container())
                        && driver.shared.policy.approval_scope(&call).ok().as_ref()
                            != current.binding.as_ref().map(ApprovalBinding::scope))
                    || tool.availability() == ToolAvailability::Revoked
                    || !driver.authorized()
                    || context.check_active().is_err()
                {
                    return refused();
                }
                let permit = if let Some((deadline, check)) = permit {
                    if StdInstant::now() >= deadline {
                        return refused();
                    }
                    let Some(consume) = check() else {
                        return refused();
                    };
                    if !driver.authorized() {
                        return refused();
                    }
                    Some((deadline, consume))
                } else {
                    None
                };
                let delivery = emit_control(
                    &driver.shared,
                    active,
                    call.run(),
                    EventPayload::ToolStarted(ToolStartedInfo {
                        call: call.call().clone(),
                        tool: call.tool().clone(),
                        args_preview: driver.shared.policy.tool_started_preview(&call).ok(),
                    }),
                );
                apply_required_control_outcome(active, delivery);
                if active.terminal.is_some()
                    || active.force_terminal.is_some()
                    || context.check_active().is_err()
                    || tool.availability() == ToolAvailability::Revoked
                    || !driver.authorized()
                {
                    return refused();
                }
                if let Some((deadline, consume)) = permit {
                    if StdInstant::now() >= deadline {
                        return refused();
                    }
                    consume();
                }
                if let Some(current) = active.current.as_mut() {
                    current.dispatched = true;
                }
            }
            let outcome = tool.execute(&call, &context);
            let backend = tool.backend_state();
            (outcome, backend)
        });
        // The context retains the original deadline. A cooperative tool may
        // need bounded time to stop its work and report the actual effects.
        let cleanup_deadline = tool_deadline
            .checked_add(TOOL_CLEANUP_GRACE)
            .map_or(run_deadline, |deadline| deadline.min(run_deadline));
        let mut cancelled_first = false;
        let joined = loop {
            if token.is_cancelled() {
                cancelled_first = true;
                break None;
            }
            if StdInstant::now() >= run_deadline {
                break None;
            }
            tokio::select! {
                biased;
                joined = &mut handle => break Some(joined),
                () = wake.notified() => {
                    if token.is_cancelled() {
                        cancelled_first = true;
                        break None;
                    }
                }
                () = tokio::time::sleep_until(tokio::time::Instant::from_std(cleanup_deadline)) => break None,
            }
        };
        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return Err(Terminal::cancelled());
        };
        if &active.run != run {
            return Err(Terminal::cancelled());
        }
        match joined {
            Some(Ok((outcome, backend))) => {
                active.outcome_slot = Some((call_id, bound_outcome(&self.shared, outcome)));
                if backend == BackendState::Unavailable && active.terminal.is_none() {
                    active.force_terminal = Some(RunOutcome::Failed);
                    active.terminal_error = Some(runtime_error(
                        ErrorCategory::ToolFailure,
                        "tool backend is unavailable; run stopped before further dispatch",
                    ));
                }
                Ok(RunState::RecordingResult)
            }
            Some(Err(join)) => {
                let outcome = if join.is_panic() {
                    failed_outcome("tool worker panicked with unknown effects")
                } else {
                    cancelled_outcome("tool worker ended without an outcome")
                };
                active.outcome_slot = Some((call_id, outcome));
                Ok(RunState::RecordingResult)
            }
            None => {
                let cancelled = cancelled_first || active.cancelled || token.is_cancelled();
                let outcome = if cancelled {
                    cancelled_outcome("run cancelled while tool termination was unconfirmed")
                } else if StdInstant::now() >= run_deadline {
                    timeout_outcome("tool deadline exceeded; termination unconfirmed")
                } else {
                    timeout_outcome(
                        "tool deadline exceeded; termination and effects are unconfirmed; worker remains quarantined in the background; new tool dispatch is unavailable until termination; do not retry this operation",
                    )
                };
                active.outcome_slot = Some((call_id.clone(), outcome));
                if active.terminal.is_none() {
                    active.force_terminal = if cancelled {
                        Some(RunOutcome::Cancelled)
                    } else if StdInstant::now() >= run_deadline {
                        Some(RunOutcome::LimitReached)
                    } else {
                        None
                    };
                }
                drop(state);
                // Ownership is retained: the worker stays quarantined until
                // it actually terminates, and no next call or new run can
                // start meanwhile. The model may still receive the outcome
                // and explain the uncertainty without dispatching tools.
                self.quarantine_tool(run, call_id, handle).await;
                Ok(RunState::RecordingResult)
            }
        }
    }
}
