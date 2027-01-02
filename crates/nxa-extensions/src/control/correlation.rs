use super::*;

impl ExtensionControl {
    /// Host-only eventual run correlation for an accepted queued prompt.
    /// The host binds the admitted `OperationScope` while the receipt is
    /// pending or finished `202`, so revocation or expiry after the runtime
    /// accepted the run cannot lose its identity. A different run conflicts.
    pub fn correlate_queued_run(
        &self,
        scope: &OperationScope,
        operation_id: &str,
        run: &str,
    ) -> Result<(), ControlError> {
        if !valid_id(operation_id) || !valid_id(run) {
            return Err(ControlError::Invalid);
        }
        let update = OperationCorrelation {
            session: None,
            run: Some(run.to_owned()),
        };
        validate_correlation(&update)?;
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let scope_key = scope.clone();
        let other_scope_bytes: usize = inner
            .scopes
            .iter()
            .filter(|(key, _)| **key != scope_key)
            .map(|(_, scope)| scope.receipt_bytes())
            .sum();
        let merged = {
            let scope = inner.scopes.get(&scope_key).ok_or(ControlError::Conflict)?;
            let receipt = scope
                .receipts
                .iter()
                .find(|receipt| receipt.operation_id == operation_id)
                .ok_or(ControlError::Conflict)?;
            let eligible = matches!(receipt.state, ReceiptState::Pending)
                || matches!(receipt.state, ReceiptState::Finished { status: 202, .. });
            if !eligible || receipt.live_operation != Some(Operation::QueueAdd) {
                return Err(ControlError::Conflict);
            }
            let mut merged = receipt.correlation.clone();
            merge_correlation(&mut merged, &update)?;
            let old_receipt_bytes = receipt.receipt_bytes();
            let new_receipt_bytes = receipt_bytes_for(
                &receipt.operation_id,
                &receipt.digest,
                &merged,
                &receipt.state,
            );
            let projected_scope = scope
                .receipt_bytes()
                .saturating_sub(old_receipt_bytes)
                .saturating_add(new_receipt_bytes);
            if projected_scope > MAX_RECEIPT_BYTES
                || other_scope_bytes.saturating_add(projected_scope) > MAX_LEDGER_BYTES
            {
                return Err(ControlError::Limit);
            }
            merged
        };
        let prior_correlation = {
            let scope = inner
                .scopes
                .get_mut(&scope_key)
                .ok_or(ControlError::Conflict)?;
            let receipt = scope
                .receipts
                .iter_mut()
                .find(|receipt| receipt.operation_id == operation_id)
                .ok_or(ControlError::Conflict)?;
            let prior_correlation = receipt.correlation.clone();
            receipt.correlation = merged;
            prior_correlation
        };
        if let Err(error) = inner.commit() {
            if let Some(scope) = inner.scopes.get_mut(&scope_key)
                && let Some(receipt) = scope
                    .receipts
                    .iter_mut()
                    .find(|receipt| receipt.operation_id == operation_id)
            {
                receipt.correlation = prior_correlation;
            }
            return Err(error);
        }
        Ok(())
    }
    /// Host-only reconciliation of one interrupted entry. Reconciliation never
    /// dispatches or re-arms an operation.
    pub fn reconcile_operation(
        &self,
        scope: &OperationScope,
        operation_id: &str,
        outcome: ReconcileOutcome,
        update: OperationCorrelation,
    ) -> Result<(), ControlError> {
        validate_correlation(&update)?;
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let other_scope_bytes: usize = inner
            .scopes
            .iter()
            .filter(|(key, _)| *key != scope)
            .map(|(_, record)| record.receipt_bytes())
            .sum();
        let (merged, scope_base, old_bytes) = {
            let scope_record = inner.scopes.get(scope).ok_or(ControlError::Conflict)?;
            let receipt = scope_record
                .receipts
                .iter()
                .find(|receipt| receipt.operation_id == operation_id)
                .ok_or(ControlError::Conflict)?;
            if !matches!(receipt.state, ReceiptState::Interrupted) {
                return Err(ControlError::Conflict);
            }
            let mut merged = receipt.correlation.clone();
            merge_correlation(&mut merged, &update)?;
            let old_bytes = receipt.correlation.session.as_ref().map_or(0, String::len)
                + receipt.correlation.run.as_ref().map_or(0, String::len);
            (merged, scope_record.receipt_bytes(), old_bytes)
        };
        let new_bytes = merged.session.as_ref().map_or(0, String::len)
            + merged.run.as_ref().map_or(0, String::len);
        let delta = new_bytes.saturating_sub(old_bytes);
        if scope_base + delta > MAX_RECEIPT_BYTES
            || other_scope_bytes + scope_base + delta > MAX_LEDGER_BYTES
        {
            return Err(ControlError::Limit);
        }
        let prior_state;
        let prior_resolved;
        let prior_correlation;
        {
            let scope_record = inner.scopes.get_mut(scope).ok_or(ControlError::Conflict)?;
            let receipt = scope_record
                .receipts
                .iter_mut()
                .find(|receipt| receipt.operation_id == operation_id)
                .ok_or(ControlError::Conflict)?;
            prior_state = receipt.state.clone();
            prior_resolved = receipt.resolved_ms;
            prior_correlation = receipt.correlation.clone();
            receipt.correlation = merged;
            receipt.state = ReceiptState::Reconciled { outcome };
            receipt.resolved_ms = Some(now_ms);
        }
        if let Err(error) = inner.commit() {
            if let Some(scope_record) = inner.scopes.get_mut(scope)
                && let Some(receipt) = scope_record
                    .receipts
                    .iter_mut()
                    .find(|receipt| receipt.operation_id == operation_id)
            {
                receipt.state = prior_state;
                receipt.resolved_ms = prior_resolved;
                receipt.correlation = prior_correlation;
            }
            return Err(error);
        }
        Ok(())
    }
    /// Reserve and authenticate an operation receipt before dispatch. Replays
    /// require a live grant for the same operation, installation and clock.
    pub fn begin_operation(
        self: &Arc<Self>,
        token: &str,
        installation: &str,
        operation: Operation,
        operation_id: &str,
        normalized: &[u8],
    ) -> Result<OperationReceipt, ControlError> {
        self.begin_operation_correlated(
            token,
            installation,
            operation,
            operation_id,
            normalized,
            OperationCorrelation::default(),
        )
    }
    pub fn begin_operation_correlated(
        self: &Arc<Self>,
        token: &str,
        installation: &str,
        operation: Operation,
        operation_id: &str,
        normalized: &[u8],
        correlation: OperationCorrelation,
    ) -> Result<OperationReceipt, ControlError> {
        self.begin_operation_correlated_for(
            token,
            installation,
            operation,
            operation_id,
            normalized,
            correlation,
            None,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_operation_correlated_for(
        self: &Arc<Self>,
        token: &str,
        installation: &str,
        operation: Operation,
        operation_id: &str,
        normalized: &[u8],
        correlation: OperationCorrelation,
        target: Option<&ScopedSession>,
    ) -> Result<OperationReceipt, ControlError> {
        if !valid_id(operation_id)
            || normalized.is_empty()
            || normalized.len() > MAX_NORMALIZED_BYTES
            || !matches!(
                operation,
                Operation::SessionCreate
                    | Operation::HistoryRewind
                    | Operation::SessionClose
                    | Operation::RunSubmit
                    | Operation::RunCancel
                    | Operation::QueueAdd
                    | Operation::RunSteer
                    | Operation::SessionRestore
            )
        {
            return Err(ControlError::Invalid);
        }
        validate_correlation(&correlation)?;
        let digest = sha256(normalized);
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let (scope_key, live_target) = {
            let grant = authorize_locked(&inner, token, installation, operation, now_ms)?;
            if let Some(target) = target
                && (!Arc::ptr_eq(&target.control, self)
                    || target.token != token
                    || target.installation != installation
                    || target.operation != operation
                    || correlation.session.as_deref() != Some(target.session.as_str())
                    || grant.spec.generation != target.generation
                    || grant.spec.expires_ms != target.expires_ms
                    || !grant.session_matches(&target.session, &target.identity))
            {
                return Err(ControlError::Forbidden);
            }
            let live_target = target.map(|target| target.identity.clone()).or_else(|| {
                correlation
                    .session
                    .as_ref()
                    .and_then(|id| grant.session_identity(id))
                    .cloned()
            });
            (grant.scope(), live_target)
        };
        let mut expired_all = inner.expire_all(now_ms);
        let other_scope_bytes: usize = inner
            .scopes
            .iter()
            .filter(|(scope, _)| **scope != scope_key)
            .map(|(_, scope)| scope.receipt_bytes())
            .sum();

        enum Action {
            Replay { status: u16, body: Vec<u8> },
            Conflict,
            Expired,
            Limit,
            New,
        }

        let (action, changed) = {
            let record = inner
                .scopes
                .get_mut(&scope_key)
                .ok_or(ControlError::Storage)?;
            expired_all |= record.expire_receipts(now_ms);
            let mut changed = expired_all;
            let action = if let Some(receipt) = record
                .receipts
                .iter()
                .find(|receipt| receipt.operation_id == operation_id)
            {
                if receipt.digest != digest {
                    Action::Conflict
                } else {
                    match &receipt.state {
                        ReceiptState::Finished { status, body } => Action::Replay {
                            status: *status,
                            body: body.clone(),
                        },
                        ReceiptState::Pending
                        | ReceiptState::Interrupted
                        | ReceiptState::Reconciled { .. } => Action::Conflict,
                    }
                }
            } else if record.expired_operations.contains(operation_id) {
                Action::Expired
            } else {
                let estimate = 96
                    + operation_id.len()
                    + digest.len()
                    + RECEIPT_CORRELATION_RESERVE
                    + if operation == Operation::HistoryRewind {
                        // The single synchronous peer owner may return a bounded
                        // editable prompt. Admit its reply before forking.
                        32 * 1024
                    } else {
                        RECEIPT_RESPONSE_RESERVE
                    };
                if record.receipts.len() >= MAX_RECEIPTS
                    || record.receipt_bytes() + estimate > MAX_RECEIPT_BYTES
                    || other_scope_bytes + record.receipt_bytes() + estimate > MAX_LEDGER_BYTES
                {
                    Action::Limit
                } else {
                    record.receipts.push(Receipt {
                        live_target,
                        live_operation: Some(operation),
                        operation_id: operation_id.to_owned(),
                        digest,
                        created_ms: now_ms,
                        resolved_ms: None,
                        state: ReceiptState::Pending,
                        correlation,
                    });
                    changed = true;
                    Action::New
                }
            };
            (action, changed)
        };
        if changed && let Err(error) = inner.commit() {
            if matches!(&action, Action::New)
                && let Some(record) = inner.scopes.get_mut(&scope_key)
                && let Some(receipt) = record
                    .receipts
                    .iter_mut()
                    .find(|receipt| receipt.operation_id == operation_id)
            {
                receipt.state = ReceiptState::Interrupted;
                receipt.resolved_ms = None;
            }
            return Err(error);
        }
        match action {
            Action::Replay { status, body } => Ok(OperationReceipt::Replay { status, body }),
            Action::Conflict => Err(ControlError::Conflict),
            Action::Expired => Err(ControlError::Expired),
            Action::Limit => Err(ControlError::Limit),
            Action::New => Ok(OperationReceipt::Reserved(ReceiptHandle {
                token: token.to_owned(),
                operation_id: operation_id.to_owned(),
                control: Arc::clone(self),
                completed: false,
            })),
        }
    }
    pub(super) fn correlate_operation(
        &self,
        token: &str,
        operation_id: &str,
        update: &OperationCorrelation,
    ) -> Result<(), ControlError> {
        validate_correlation(update)?;
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let scope_key = inner
            .grants
            .get(token)
            .ok_or(ControlError::Conflict)?
            .scope();
        let other_scope_bytes: usize = inner
            .scopes
            .iter()
            .filter(|(key, _)| **key != scope_key)
            .map(|(_, scope)| scope.receipt_bytes())
            .sum();
        let (merged, projected_scope) = {
            let scope = inner.scopes.get(&scope_key).ok_or(ControlError::Conflict)?;
            let receipt = scope
                .receipts
                .iter()
                .find(|receipt| receipt.operation_id == operation_id)
                .ok_or(ControlError::Conflict)?;
            if !matches!(receipt.state, ReceiptState::Pending) {
                return Err(ControlError::Conflict);
            }
            let mut merged = receipt.correlation.clone();
            merge_correlation(&mut merged, update)?;
            let old_receipt_bytes = receipt.receipt_bytes();
            let new_receipt_bytes = receipt_bytes_for(
                &receipt.operation_id,
                &receipt.digest,
                &merged,
                &receipt.state,
            );
            let projected_scope = scope
                .receipt_bytes()
                .saturating_sub(old_receipt_bytes)
                .saturating_add(new_receipt_bytes);
            (merged, projected_scope)
        };
        if projected_scope > MAX_RECEIPT_BYTES
            || other_scope_bytes.saturating_add(projected_scope) > MAX_LEDGER_BYTES
        {
            return Err(ControlError::Limit);
        }
        {
            let scope = inner
                .scopes
                .get_mut(&scope_key)
                .ok_or(ControlError::Conflict)?;
            let receipt = scope
                .receipts
                .iter_mut()
                .find(|receipt| receipt.operation_id == operation_id)
                .ok_or(ControlError::Conflict)?;
            receipt.correlation = merged;
        }
        if let Err(error) = inner.commit() {
            if let Some(scope) = inner.scopes.get_mut(&scope_key)
                && let Some(receipt) = scope
                    .receipts
                    .iter_mut()
                    .find(|receipt| receipt.operation_id == operation_id)
            {
                receipt.state = ReceiptState::Interrupted;
                receipt.resolved_ms = None;
            }
            return Err(error);
        }
        Ok(())
    }
    pub(super) fn finish_operation(
        &self,
        token: &str,
        operation_id: &str,
        result: Option<(u16, Vec<u8>)>,
    ) -> Result<(), ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let scope_key = inner
            .grants
            .get(token)
            .ok_or(ControlError::Conflict)?
            .scope();
        let now_ms = inner.now_ms;
        let pending = inner
            .scopes
            .get(&scope_key)
            .and_then(|scope| {
                scope
                    .receipts
                    .iter()
                    .find(|receipt| receipt.operation_id == operation_id)
            })
            .filter(|receipt| matches!(receipt.state, ReceiptState::Pending))
            .ok_or(ControlError::Conflict)?;
        // Create/restore reserve their receipt before binding a session.
        let live_target = pending.live_target.clone().or_else(|| {
            let id = pending.correlation.session.as_ref()?;
            inner.grants.get(token)?.session_identity(id).cloned()
        });
        let _expired_all = inner.expire_all(now_ms);
        let mut limit_exceeded = false;
        let other_scope_bytes: usize = inner
            .scopes
            .iter()
            .filter(|(key, _)| **key != scope_key)
            .map(|(_, scope)| scope.receipt_bytes())
            .sum();
        {
            let scope = inner
                .scopes
                .get_mut(&scope_key)
                .ok_or(ControlError::Conflict)?;
            let scope_base = scope.receipt_bytes();
            let receipt = scope
                .receipts
                .iter_mut()
                .find(|receipt| receipt.operation_id == operation_id)
                .ok_or(ControlError::Conflict)?;
            if !matches!(receipt.state, ReceiptState::Pending) {
                return Err(ControlError::Conflict);
            }
            let old_receipt_bytes = receipt.receipt_bytes();
            let mut accepted = match result {
                Some((status, body)) => Some((status, body)),
                None => {
                    receipt.state = ReceiptState::Interrupted;
                    receipt.resolved_ms = None;
                    None
                }
            };
            if let Some((status, body)) = accepted.take() {
                let finished_bytes = finished_receipt_bytes(
                    &receipt.operation_id,
                    &receipt.digest,
                    &receipt.correlation,
                    status,
                    body.len(),
                );
                let projected_scope = scope_base
                    .saturating_sub(old_receipt_bytes)
                    .saturating_add(finished_bytes);
                let total = other_scope_bytes.saturating_add(projected_scope);
                if projected_scope > MAX_RECEIPT_BYTES || total > MAX_LEDGER_BYTES {
                    receipt.state = ReceiptState::Interrupted;
                    receipt.resolved_ms = None;
                    limit_exceeded = true;
                } else {
                    receipt.state = ReceiptState::Finished { status, body };
                    receipt.live_target = live_target;
                    receipt.resolved_ms = Some(now_ms);
                }
            }
        }
        if let Err(error) = inner.commit() {
            if !limit_exceeded
                && let Some(scope) = inner.scopes.get_mut(&scope_key)
                && let Some(receipt) = scope
                    .receipts
                    .iter_mut()
                    .find(|receipt| receipt.operation_id == operation_id)
            {
                receipt.state = ReceiptState::Interrupted;
                receipt.resolved_ms = None;
            }
            return Err(error);
        }
        if limit_exceeded {
            return Err(ControlError::Limit);
        }
        Ok(())
    }
    pub(super) fn interrupt_operation(&self, token: &str, operation_id: &str) {
        let mut inner = self.inner.lock().expect("control lockable");
        if inner.degraded {
            return;
        }
        let Some(scope_key) = inner.grants.get(token).map(Grant::scope) else {
            return;
        };
        let Some(scope) = inner.scopes.get_mut(&scope_key) else {
            return;
        };
        let Some(receipt) = scope
            .receipts
            .iter_mut()
            .find(|receipt| receipt.operation_id == operation_id)
        else {
            return;
        };
        if matches!(receipt.state, ReceiptState::Pending) {
            receipt.state = ReceiptState::Interrupted;
            receipt.resolved_ms = None;
            let _ = inner.commit();
        }
    }
    /// Reserve one accepted run before runtime admission. Refused submissions
    /// drop the ticket without spending quota; accepted submissions commit it.
    pub fn reserve_run(
        self: &Arc<Self>,
        scoped: &ScopedSession,
    ) -> Result<RunReservation, ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        if scoped.operation != Operation::RunSubmit {
            return Err(ControlError::Forbidden);
        }
        let grant = authorize_mut(
            &mut inner,
            &scoped.token,
            &scoped.installation,
            Operation::RunSubmit,
            now_ms,
        )?;
        if grant.spec.expires_ms != scoped.expires_ms
            || !grant.session_matches(&scoped.session, &scoped.identity)
        {
            return Err(ControlError::Unauthorized);
        }
        if grant.accepted_runs.saturating_add(grant.reserved_runs) >= grant.spec.max_runs {
            return Err(ControlError::Limit);
        }
        grant.reserved_runs += 1;
        Ok(RunReservation {
            control: Arc::clone(self),
            token: scoped.token.clone(),
            installation: scoped.installation.clone(),
            session: scoped.session.clone(),
            identity: Arc::clone(&scoped.identity),
            state: ReservationState::Reserved,
        })
    }
}
