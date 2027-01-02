use super::*;

impl Runtime {
    pub(super) fn admit_candidates(
        &self,
        active: &mut ActiveRun,
        turn: &TurnId,
        candidates: Vec<CallCandidate>,
        reasoning: &str,
    ) -> Result<(), Terminal> {
        let run = active.run.clone();
        let mut denied_results = Vec::new();
        let mut trace = (!reasoning.is_empty()).then(|| reasoning.to_owned());
        for (index, candidate) in candidates.into_iter().enumerate() {
            if self
                .shared
                .limits
                .check_tool_calls_for_turn(index as u32)
                .is_err()
            {
                return Err(Terminal::limit("tool call budget for turn exhausted"));
            }
            if self
                .shared
                .limits
                .check_tool_calls_for_run(active.calls_used)
                .is_err()
            {
                return Err(Terminal::limit("tool call budget for run exhausted"));
            }
            // Every admitted candidate consumes the per-run budget,
            // including unknown-tool and invalid-argument denials.
            active.calls_used += 1;
            let call = self.next_call_id(active)?;
            let Some(registered) = self
                .shared
                .tools
                .get(candidate.tool_name())
                .filter(|_| !active.child_follow_up)
                .filter(|_| {
                    active
                        .constraints
                        .as_ref()
                        .is_none_or(|c| c.permits(candidate.tool_name()))
                })
            else {
                let outcome = bound_outcome(&self.shared, denied_outcome("unknown tool"));
                denied_results.push(denied_context(
                    active,
                    &candidate,
                    &call,
                    &outcome,
                    trace.take(),
                )?);
                record_denied(&self.shared, active, &run, call, outcome);
                if active.terminal.is_some() {
                    break;
                }
                continue;
            };
            let tool_id = registered.spec.id().clone();
            let schema = if active.allow_helper_edits && candidate.tool_name() == "delegate_start" {
                self.shared
                    .helper_edit_schema
                    .as_ref()
                    .map_or(&registered.schema, |(_, schema)| schema)
            } else {
                &registered.schema
            };
            let args = match schema.validate(
                candidate.arguments_json(),
                self.shared.limits.max_arg_assembly_bytes,
            ) {
                Ok(args) => args,
                Err(error) => {
                    let outcome = bound_outcome(&self.shared, denied_outcome(error.message()));
                    denied_results.push(denied_context(
                        active,
                        &candidate,
                        &call,
                        &outcome,
                        trace.take(),
                    )?);
                    record_denied(&self.shared, active, &run, call, outcome);
                    if active.terminal.is_some() {
                        break;
                    }
                    continue;
                }
            };
            if active.terminal.is_some() {
                break;
            }
            let tool_access = registered.access;
            let queued = QueuedCall {
                call: ToolCall::new(
                    active.run.clone(),
                    turn.clone(),
                    call.clone(),
                    tool_id.clone(),
                    args,
                ),
                item_key: candidate.item_key().to_owned(),
                provider_ref: candidate.provider_ref().to_owned(),
                needs_approval: self.shared.policy.requires_approval(tool_access, &tool_id),
                access: tool_access,
            };
            let item = ModelContextItem::assistant_call_with_reasoning(
                candidate.item_key(),
                candidate.provider_ref(),
                queued.call.clone(),
                trace.take(),
            )
            .map_err(Terminal::failed)?;
            active.conversation.push(item);
            active.queue.push_back(queued);
        }
        active.conversation.extend(denied_results);
        Ok(())
    }
    pub(super) fn next_call_id(&self, active: &mut ActiveRun) -> Result<CallId, Terminal> {
        let call = CallId::new(format!(
            "c{:x}-{}-{}",
            self.shared.incarnation, active.run_n, active.call_seq
        ))
        .map_err(|_| Terminal::failed_internal("call identity is invalid"))?;
        active.call_seq += 1;
        Ok(call)
    }
    pub(super) async fn on_validating(&self, run: &RunId) -> Result<RunState, Terminal> {
        let mut escalate = false;
        if !self.hooks.is_empty() {
            let candidate = {
                let state = self.shared.state.lock().await;
                state
                    .active
                    .as_ref()
                    .filter(|a| &a.run == run && a.terminal.is_none())
                    .and_then(|a| a.queue.front())
                    .map(|q| (q.call.clone(), q.access))
            };
            if let Some((call, access)) = candidate {
                escalate = self
                    .gate(run, HookPoint::BeforeToolExecution, Some(&call))
                    .await?;
                if access != ToolAccess::Read {
                    escalate |= self
                        .gate(run, HookPoint::BeforeFileMutation, Some(&call))
                        .await?;
                }
            }
        }
        let mut state = self.shared.state.lock().await;
        if !self.authorized() {
            return Err(Terminal::refused());
        }
        let Some(active) = state.active.as_mut() else {
            return Err(Terminal::cancelled());
        };
        if active.terminal.is_some() {
            return Ok(RunState::Finished);
        }
        if &active.run != run || active.cancelled || active.token.is_cancelled() {
            return Err(Terminal::cancelled());
        }
        if StdInstant::now() >= active.deadline {
            return Err(Terminal::limit("run duration exhausted"));
        }
        let Some(mut queued) = active.queue.pop_front() else {
            return Ok(RunState::Preparing);
        };
        let port = &self.shared.tools[queued.call.tool().name()].port;
        if port.availability() == ToolAvailability::Revoked {
            return Ok(deny_queued(active, queued, "tool registration was revoked"));
        }
        if self.shared.policy.validate().is_err() {
            // An invalid policy can neither authorize an automatic call nor
            // mint a scoped approval. Fail closed with the same recorded
            // denial the automatic path would produce, without dispatching.
            let call = queued.call.call().clone();
            active.outcome_slot =
                Some((call, denied_outcome("policy no longer authorizes dispatch")));
            active.current = Some(CurrentCall {
                call: queued.call,
                item_key: queued.item_key,
                provider_ref: queued.provider_ref,
                binding: None,
                dispatched: false,
            });
            return Ok(RunState::RecordingResult);
        }
        if self.shared.policy.is_development() || self.shared.policy.is_container() {
            let approval = self.shared.policy.call_requires_approval(
                &queued.call,
                self.shared
                    .session_directories
                    .lock()
                    .expect("session permissions lock")
                    .get(&active.session)
                    .filter(|_| self.decision_provider.is_none() && self.authority.is_none())
                    .map_or(&[], Vec::as_slice),
                queued.access,
            );
            queued.needs_approval = match approval {
                Ok(needs_approval) => needs_approval,
                Err(error) => {
                    active.outcome_slot = Some((
                        queued.call.call().clone(),
                        ToolOutcome::new(
                            ExecutionStatus::Denied,
                            EffectState::NotStarted,
                            Evidence::HostObserved,
                            error.message(),
                            false,
                        )
                        .expect("validated policy error builds a denial"),
                    ));
                    active.current = Some(CurrentCall {
                        call: queued.call,
                        item_key: queued.item_key,
                        provider_ref: queued.provider_ref,
                        binding: None,
                        dispatched: false,
                    });
                    return Ok(RunState::RecordingResult);
                }
            };
        }
        if escalate && !queued.needs_approval {
            if self.shared.policy.is_unrestricted() {
                return Ok(deny_queued(
                    active,
                    queued,
                    "required approval is unavailable for native execution",
                ));
            }
            // A stricter gate cannot turn a failing automatic scope check
            // into a broader manual grant.
            let scope = self.shared.policy.authorize_with_directories(
                &queued.call,
                self.shared
                    .session_directories
                    .lock()
                    .expect("session permissions lock")
                    .get(&active.session)
                    .filter(|_| self.decision_provider.is_none() && self.authority.is_none())
                    .map_or(&[], Vec::as_slice),
                queued.access,
            );
            if scope.is_err() || scope.ok() != self.shared.policy.approval_scope(&queued.call).ok()
            {
                return Ok(deny_queued(
                    active,
                    queued,
                    "hook requires an unavailable approval scope",
                ));
            }
            queued.needs_approval = true;
        }
        if active.read_only && (queued.needs_approval || queued.access != ToolAccess::Read) {
            // Read-only runs never prompt and never execute: the denial is
            // recorded exactly like the no-handler denial below, so no
            // approval card is minted and no grant can exist to approve.
            let call = queued.call.call().clone();
            active.outcome_slot = Some((
                call,
                denied_outcome("confirmation required but the run is read-only"),
            ));
            active.current = Some(CurrentCall {
                call: queued.call,
                item_key: queued.item_key,
                provider_ref: queued.provider_ref,
                binding: None,
                dispatched: false,
            });
            return Ok(RunState::RecordingResult);
        }
        if queued.needs_approval
            && self.decision_provider.is_none()
            && (!self.shared.has_approval_handler || self.authority.is_some())
        {
            let call = queued.call.call().clone();
            active.outcome_slot = Some((
                call,
                denied_outcome("confirmation required and no approval handler exists"),
            ));
            active.current = Some(CurrentCall {
                call: queued.call,
                item_key: queued.item_key,
                provider_ref: queued.provider_ref,
                binding: None,
                dispatched: false,
            });
            return Ok(RunState::RecordingResult);
        }
        if !queued.needs_approval {
            active.current = Some(CurrentCall {
                call: queued.call,
                item_key: queued.item_key,
                provider_ref: queued.provider_ref,
                binding: None,
                dispatched: false,
            });
            return Ok(RunState::ExecutingTool);
        }
        if self
            .shared
            .limits
            .check_concurrent_ops(active.pending.len())
            .is_err()
        {
            return Err(Terminal::limit("concurrent operation budget exhausted"));
        }
        let approval_n = active.approval_seq;
        active.approval_seq += 1;
        let approval = ApprovalId::new(format!(
            "a{:x}-{}-{approval_n}",
            self.shared.incarnation, active.run_n
        ))
        .map_err(|_| Terminal::failed_internal("approval identity is invalid"))?;
        let scope = self
            .shared
            .policy
            .approval_scope(&queued.call)
            .map_err(Terminal::failed)?;
        let preview = match port.approval_preview(&queued.call) {
            Ok(None) => self
                .shared
                .policy
                .approval_preview(&queued.call)
                .map_err(Terminal::failed)?,
            Ok(Some(preview)) => {
                if crate::policy::reject_secret_text(&preview).is_err() {
                    return Ok(deny_queued(
                        active,
                        queued,
                        "tool arguments may contain secret material",
                    ));
                }
                preview
            }
            Err(error)
                if matches!(
                    error.category(),
                    ErrorCategory::InvalidInput
                        | ErrorCategory::ResourceLimit
                        | ErrorCategory::PermissionDenied
                ) =>
            {
                return Ok(deny_queued(active, queued, error.message()));
            }
            Err(error) => return Err(Terminal::failed(error)),
        };
        let now_elapsed = active.started.elapsed();
        let expires_at_elapsed = now_elapsed
            .saturating_add(self.shared.limits.approval_expiry)
            .min(self.shared.limits.run_duration);
        let binding = ApprovalBinding::new(
            approval.clone(),
            active.run.clone(),
            queued.call.call().clone(),
            queued.call.tool().clone(),
            queued.call.args().clone(),
            scope,
            expires_at_elapsed,
            self.shared.policy.revision(),
        );
        // Only the operator can use or mint reusable grants.
        // An approval awaiting result review must not seed a cache before
        // the review can refuse it.
        let reusable = !escalate
            && active.authority.is_none()
            && !self
                .hooks
                .iter()
                .any(|hook| hook.registration.point() == HookPoint::AfterApprovalDecision);
        let run_tool = reusable && port.allows_run_approval();
        let summary = format!("run tool {}", queued.call.tool().name());
        let mut notice = ApprovalNotice::new(
            approval.clone(),
            queued.call.call().clone(),
            summary,
            binding.scope().as_str(),
            expires_at_elapsed,
        )
        .map_err(Terminal::failed)?
        .with_full_args_preview(preview)
        .map_err(Terminal::failed)?;
        notice.run_tool = run_tool;
        notice.session_directory = self
            .shared
            .policy
            .approval_directory(&queued.call)
            .map_err(Terminal::failed)?
            .filter(|_| reusable)
            .map(|path| path.to_string_lossy().into_owned());
        notice.validate().map_err(Terminal::failed)?;
        if self.decision_provider.is_some() {
            // Do not install an operator-resolvable notice. A binding identifies
            // the exact pending call, but is not itself a delegated permit.
            active.current = Some(CurrentCall {
                call: queued.call,
                item_key: queued.item_key,
                provider_ref: queued.provider_ref,
                binding: Some(binding),
                dispatched: false,
            });
            return Ok(RunState::ExecutingTool);
        }
        if run_tool
            && (active.run_tool_grants.get(binding.tool()) == Some(binding.scope())
                || self
                    .shared
                    .session_tool_grants
                    .lock()
                    .expect("session tool permissions lock")
                    .get(&active.session)
                    .and_then(|grants| grants.get(binding.tool()))
                    == Some(binding.scope()))
        {
            active.current = Some(CurrentCall {
                call: queued.call,
                item_key: queued.item_key,
                provider_ref: queued.provider_ref,
                binding: Some(binding),
                dispatched: false,
            });
            return Ok(RunState::ExecutingTool);
        }
        // A proposal is not an approval. Do not publish a resolvable notice
        // until the pre-request gate has settled outside the state lock.
        if self
            .hooks
            .iter()
            .any(|h| h.registration.point() == HookPoint::BeforeApprovalRequest)
        {
            drop(state);
            self.gate(run, HookPoint::BeforeApprovalRequest, Some(&queued.call))
                .await?;
            state = self.shared.state.lock().await;
        }
        let active = state
            .active
            .as_mut()
            .filter(|a| &a.run == run && !a.token.is_cancelled() && a.terminal.is_none())
            .ok_or_else(Terminal::cancelled)?;
        if binding.is_expired(active.started.elapsed())
            || port.availability() == ToolAvailability::Revoked
        {
            return Ok(deny_queued(
                active,
                queued,
                "approval request is no longer available",
            ));
        }
        active.pending.insert(
            approval.clone(),
            PendingApproval {
                binding: binding.clone(),
                run_tool,
                directory: notice
                    .session_directory
                    .as_ref()
                    .map(std::path::PathBuf::from),
            },
        );
        active.current = Some(CurrentCall {
            call: queued.call,
            item_key: queued.item_key,
            provider_ref: queued.provider_ref,
            binding: Some(binding),
            dispatched: false,
        });
        let delivery = emit_control(
            &self.shared,
            active,
            run,
            EventPayload::ApprovalRequired(notice),
        );
        apply_required_control_outcome(active, delivery);
        Ok(RunState::AwaitingApproval)
    }
}
