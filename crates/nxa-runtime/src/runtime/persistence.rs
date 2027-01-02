use super::*;

impl Runtime {
    pub(super) fn check_store_write(&self) -> Result<(), AgentError> {
        if self.shared.store_uncertain.load(Ordering::SeqCst) {
            return Err(runtime_error(
                ErrorCategory::StorageFailure,
                "session store requires reconciliation",
            ));
        }
        Ok(())
    }
    pub(super) async fn persist_write(
        &self,
        session: &SessionId,
        run: &RunId,
        write: StoreWrite,
    ) -> Result<(), AgentError> {
        let Some(store) = self.shared.session_store.clone() else {
            return Ok(());
        };
        self.check_store_write()?;
        let wait = match &write {
            StoreWrite::Intent(_) | StoreWrite::Input { .. } => StoreWait::CancelAware,
            StoreWrite::Outcome(_) => StoreWait::Required,
            StoreWrite::Sources(_, wait) => *wait,
        };
        let owner = run.clone();
        let session = session.clone();
        let worker = tokio::task::spawn_blocking(move || {
            let mut store = store.lock().map_err(|_| {
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                )
            })?;
            write.commit(store.as_mut(), &session, &owner)?;
            Ok(store.take_size_warning(&session))
        });
        if self.await_store(run, worker, wait).await? {
            if let Some(active) = self
                .shared
                .state
                .lock()
                .await
                .active
                .as_mut()
                .filter(|a| &a.run == run)
            {
                active.session_size_warning = true;
            }
            self.shared.diagnostic(format_args!(
                "nxa-runtime: session log reached 256 MiB; persistence continues run={}",
                run.as_str(),
            ));
        }
        Ok(())
    }
    /// Commits every newly accepted context item before the runtime advances
    /// to another phase. Source history is append-only even when the active
    /// model context is later compacted.
    pub(super) async fn persist_pending_source(
        &self,
        run: &RunId,
        wait: StoreWait,
    ) -> Result<(), AgentError> {
        if self.shared.session_store.is_none() {
            return Ok(());
        }
        self.check_store_write()?;
        let (session, items, cursor) = {
            let state = self.shared.state.lock().await;
            let Some(active) = state.active.as_ref().filter(|active| &active.run == run) else {
                return Err(runtime_error(
                    ErrorCategory::StorageFailure,
                    "active session disappeared before source history commit",
                ));
            };
            if active.source_cursor > active.conversation.len() {
                return Err(runtime_error(
                    ErrorCategory::StorageFailure,
                    "active source history cursor is invalid",
                ));
            }
            (
                active.session.clone(),
                active.conversation[active.source_cursor..].to_vec(),
                active.source_cursor,
            )
        };
        if items.is_empty() {
            return Ok(());
        }
        let count = items.len();
        self.persist_write(&session, run, StoreWrite::Sources(items, wait))
            .await?;

        let mut state = self.shared.state.lock().await;
        let Some(active) = state.active.as_mut().filter(|active| &active.run == run) else {
            return Err(runtime_error(
                ErrorCategory::StorageFailure,
                "active session changed after source history commit",
            ));
        };
        if active.source_cursor != cursor {
            return Err(runtime_error(
                ErrorCategory::StorageFailure,
                "active source history cursor changed during commit",
            ));
        }
        active.source_cursor = cursor.saturating_add(count);
        Ok(())
    }
    /// Blocking writes cannot be preempted. On cancellation/deadline, allow a
    /// bounded observation-only grace period. Only an unresolved worker requires
    /// quarantine and reopening; an observed commit remains safe to continue.
    pub(super) async fn await_store<T: Send + 'static>(
        &self,
        run: &RunId,
        mut worker: JoinHandle<Result<T, AgentError>>,
        wait: StoreWait,
    ) -> Result<T, AgentError> {
        let control = {
            let state = self.shared.state.lock().await;
            state
                .active
                .as_ref()
                .filter(|active| &active.run == run)
                .map(|active| (active.token.clone(), active.wake.clone(), active.deadline))
        };
        let mut interrupted = RunOutcome::Cancelled;
        let completed = if let Some((token, wake, deadline)) = control {
            // A required write keeps waiting after cancellation, but only for a
            // bounded grace measured from when cancellation was first observed.
            let mut cancelled_bound: Option<StdInstant> = None;
            loop {
                if token.is_cancelled() {
                    match wait {
                        StoreWait::CancelAware => break None,
                        StoreWait::Required => {
                            let bound = *cancelled_bound.get_or_insert_with(|| {
                                (StdInstant::now() + REQUIRED_STORE_GRACE).min(deadline)
                            });
                            if StdInstant::now() >= bound {
                                break None;
                            }
                        }
                    }
                }
                if StdInstant::now() >= deadline {
                    interrupted = RunOutcome::LimitReached;
                    break None;
                }
                let wake_at = cancelled_bound.map_or(deadline, |bound| bound.min(deadline));
                tokio::select! {
                    result = &mut worker => {
                        break Some(result);
                    }
                    () = wake.notified() => {}
                    () = tokio::time::sleep_until(tokio::time::Instant::from_std(wake_at)) => {}
                }
            }
        } else {
            None
        };
        let completed = match completed {
            Some(result) => Some(result),
            None => tokio::time::timeout(STORE_CLEANUP_GRACE, &mut worker)
                .await
                .ok(),
        };
        if let Some(result) = completed {
            return match result {
                Ok(result) => result,
                Err(_) => {
                    self.shared.store_uncertain.store(true, Ordering::SeqCst);
                    Err(runtime_error(
                        ErrorCategory::StorageFailure,
                        "session store worker failed; reopen required",
                    ))
                }
            };
        }
        let error = runtime_error(
            ErrorCategory::StorageFailure,
            "session store write interrupted; reopen required",
        );
        self.shared.store_uncertain.store(true, Ordering::SeqCst);
        let quarantine_id = {
            let mut state = self.shared.state.lock().await;
            let quarantine_id = state.quarantine(run);
            if let Some(active) = state.active.as_mut().filter(|active| &active.run == run) {
                active.persistence_error = Some(error.clone());
                if active.terminal.is_none() {
                    active.terminal = Some(interrupted);
                }
            }
            quarantine_id
        };
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let _ = worker.await;
            shared.state.lock().await.release_quarantine(quarantine_id);
            shared.terminal_changed.notify_waiters();
        });
        Err(error)
    }
}
