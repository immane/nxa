use super::*;

impl ExtensionControl {
    /// Persistent scope inspection; no live token is required after reopen.
    pub fn inspect_scope(&self, scope: &OperationScope) -> Result<ScopeInspection, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
        if let Some(record) = inner.scopes.get(scope) {
            return Ok(ScopeInspection {
                scope: scope.clone(),
                retired: false,
                project: record.spec.project.clone(),
                models: record.spec.models.clone(),
                allowed_operations: record
                    .spec
                    .operations
                    .iter()
                    .map(|operation| operation.as_str())
                    .collect(),
                operations: record
                    .receipts
                    .iter()
                    .map(|receipt| OperationInspection {
                        scope: scope.clone(),
                        operation_id: receipt.operation_id.clone(),
                        state: receipt_inspection(&receipt.state),
                        created_ms: receipt.created_ms,
                        resolved_ms: receipt.resolved_ms,
                        correlation: receipt.correlation.clone(),
                    })
                    .collect(),
            });
        }
        let floor = inner
            .floors
            .get(&(scope.principal.clone(), scope.installation.clone()))
            .copied()
            .unwrap_or(0);
        if floor >= scope.generation && scope.generation > 0 {
            return Ok(ScopeInspection {
                scope: scope.clone(),
                retired: true,
                project: String::new(),
                models: Vec::new(),
                allowed_operations: Vec::new(),
                operations: Vec::new(),
            });
        }
        Err(ControlError::Conflict)
    }
    /// Persistent operation inspection; no live token is required.
    pub fn inspect_operation(
        &self,
        scope: &OperationScope,
        operation_id: &str,
    ) -> Result<OperationInspection, ControlError> {
        if !valid_id(operation_id) {
            return Err(ControlError::Invalid);
        }
        let inner = self.inner.lock().expect("control lockable");
        let record = inner.scopes.get(scope).ok_or(ControlError::Conflict)?;
        if let Some(inspection) = record.inspection(operation_id) {
            return Ok(inspection);
        }
        if record.expired_operations.contains(operation_id) {
            return Ok(OperationInspection {
                scope: scope.clone(),
                operation_id: operation_id.to_owned(),
                state: ReceiptInspection::Expired,
                created_ms: 0,
                resolved_ms: None,
                correlation: OperationCorrelation::default(),
            });
        }
        Err(ControlError::Conflict)
    }
    /// Host-only retirement removes a fully resolved scope record while
    /// leaving its generation floor permanently.
    pub fn retire_scope(&self, scope: &OperationScope) -> Result<(), ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let Some(record) = inner.scopes.get(scope) else {
            let floor = inner
                .floors
                .get(&(scope.principal.clone(), scope.installation.clone()))
                .copied()
                .unwrap_or(0);
            return if floor >= scope.generation && scope.generation > 0 {
                Ok(())
            } else {
                Err(ControlError::Conflict)
            };
        };
        if record.receipts.iter().any(|receipt| {
            matches!(
                receipt.state,
                ReceiptState::Pending | ReceiptState::Interrupted
            )
        }) {
            return Err(ControlError::Conflict);
        }
        let now_ms = inner.now_ms;
        if inner.grants.values().any(|grant| {
            grant.scope() == *scope && !grant.revoked && now_ms < grant.spec.expires_ms
        }) {
            return Err(ControlError::Conflict);
        }
        let grant_tokens: Vec<String> = inner
            .grants
            .iter()
            .filter(|(_, grant)| grant.scope() == *scope)
            .map(|(token, _)| token.clone())
            .collect();
        let removed = inner.scopes.remove(scope).ok_or(ControlError::Conflict)?;
        let removed_grants: Vec<(String, Grant)> = grant_tokens
            .into_iter()
            .filter_map(|token| inner.grants.remove(&token).map(|grant| (token, grant)))
            .collect();
        if let Err(error) = inner.commit() {
            inner.scopes.insert(scope.clone(), removed);
            inner.grants.extend(removed_grants);
            return Err(error);
        }
        Ok(())
    }
}
