use super::*;

impl Runtime {
    pub(super) async fn on_recording(&self, run: &RunId) -> Result<RunState, Terminal> {
        let pending_record = {
            let state = self.shared.state.lock().await;
            state
                .active
                .as_ref()
                .filter(|active| &active.run == run)
                .and_then(|active| {
                    active
                        .outcome_slot
                        .as_ref()
                        .map(|(call, outcome)| {
                            let outcome = bound_outcome(&self.shared, outcome.clone());
                            ToolOutcomeRecord {
                                run: active.run.clone(),
                                call: call.clone(),
                                status: outcome.status(),
                                effect: outcome.effect(),
                                evidence: outcome.evidence(),
                                truncated: outcome.is_truncated(),
                            }
                        })
                        .map(|record| (active.session.clone(), record))
                })
        };
        let persistence_error = if let Some((session, record)) = pending_record {
            self.persist_write(&session, run, StoreWrite::Outcome(record))
                .await
                .err()
        } else {
            None
        };
        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return Err(Terminal::cancelled());
        };
        if &active.run != run {
            return Err(Terminal::cancelled());
        }
        if let Some(error) = persistence_error {
            active.persistence_error = Some(error.clone());
            if active.terminal.is_none() {
                active.terminal = Some(RunOutcome::Failed);
                active.terminal_error = Some(error);
            }
        }
        let Some((call, outcome)) = active.outcome_slot.take() else {
            return Ok(RunState::ValidatingTools);
        };
        // Preserve the evidence for reconciliation and pair the accepted
        // call, but do not retain tool content past the grant's lifetime.
        let outcome = if active
            .current
            .as_ref()
            .is_some_and(|current| current.dispatched)
            && !self.authorized()
        {
            active.force_terminal.get_or_insert(RunOutcome::Refused);
            withheld_outcome(&outcome)
        } else {
            outcome
        };
        let outcome = bound_outcome(&self.shared, outcome);
        active.outcomes.push(OutcomeSummary {
            call: call.clone(),
            status: outcome.status(),
            effect: outcome.effect(),
            evidence: outcome.evidence(),
        });
        let mut reviewed = None;
        if let Some(current) = active.current.take() {
            if current.dispatched {
                active.dispatched_calls.insert(call.clone());
            }
            let item = ModelContextItem::tool_result(
                call.clone(),
                current.item_key,
                current.provider_ref,
                current.call.tool().clone(),
                outcome.clone(),
            )
            .map_err(Terminal::failed)?;
            active.conversation.push(item);
            reviewed = Some(current.call);
        }
        let review = HookReview::Tool {
            status: outcome.status(),
            effect: outcome.effect(),
            evidence: outcome.evidence(),
        };
        let cleanup_session = active.session.clone();
        let cleanup_call = reviewed.clone();
        let delivery = emit_control(
            &self.shared,
            active,
            run,
            EventPayload::ToolFinished(ToolFinishedInfo { call, outcome }),
        );
        apply_required_control_outcome(active, delivery);
        let forced_terminal = active.force_terminal.take();
        if let Some(outcome) = forced_terminal {
            active.terminal.get_or_insert(outcome);
        }
        drop(state);
        self.observe_cleanup(
            &cleanup_session,
            run,
            HookPoint::ToolCleanup,
            cleanup_call.as_ref(),
            review,
        );
        if let Err(error) = self.persist_pending_source(run, StoreWait::Required).await {
            let mut state = self.shared.state.lock().await;
            if let Some(active) = state.active.as_mut().filter(|active| &active.run == run) {
                active.persistence_error = Some(error.clone());
                if active.terminal.is_none() {
                    active.terminal = Some(RunOutcome::Failed);
                    active.terminal_error = Some(error);
                }
            }
            return Ok(RunState::Finished);
        }
        self.review(
            run,
            HookPoint::AfterToolExecution,
            reviewed.as_ref(),
            review,
        )
        .await?;
        self.gate(run, HookPoint::BeforeContextCompaction, None)
            .await?;
        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut().filter(|active| &active.run == run) else {
            return Err(Terminal::cancelled());
        };
        if active.terminal.is_some() {
            return Ok(RunState::Finished);
        }
        if let Some(reduction) = match compact_live_context(&self.shared, active) {
            Ok(reduction) => reduction,
            Err(_) if context_compaction::byte_projection_deferred(&self.shared, active) => None,
            Err(terminal) => return Err(terminal),
        } {
            publish_context_reduction(&self.shared, active, run, reduction);
        }
        active.source_cursor = active.conversation.len();
        if active.queue.is_empty() {
            Ok(RunState::Preparing)
        } else {
            Ok(RunState::ValidatingTools)
        }
    }
}
