use super::*;

impl ExtensionControl {
    /// A durable receipt prevents redispatch but does not entitle the caller
    /// to its original live response after replacement or reconnect.
    pub fn check_delivery(
        &self,
        token: &str,
        installation: &str,
        operation: Operation,
        operation_id: &str,
    ) -> Result<(), ControlError> {
        self.delivery_target(token, installation, operation, operation_id)
            .map(drop)
    }
    pub(super) fn delivery_target(
        &self,
        token: &str,
        installation: &str,
        operation: Operation,
        operation_id: &str,
    ) -> Result<Arc<()>, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let grant = authorize_locked(&inner, token, installation, operation, inner.now_ms)?;
        let receipt = inner
            .scopes
            .get(&grant.scope())
            .and_then(|scope| {
                scope
                    .receipts
                    .iter()
                    .find(|r| r.operation_id == operation_id)
            })
            .ok_or(ControlError::Forbidden)?;
        let session = receipt
            .correlation
            .session
            .as_deref()
            .ok_or(ControlError::Forbidden)?;
        let identity = receipt
            .live_target
            .as_ref()
            .ok_or(ControlError::Forbidden)?;
        if receipt.live_operation != Some(operation)
            || !matches!(receipt.state, ReceiptState::Finished { .. })
            || !grant.session_matches(session, identity)
        {
            return Err(ControlError::Forbidden);
        }
        Ok(identity.clone())
    }
    /// Live receipt entries across retained scopes; expired resolved entries
    /// are compacted by operation inspection/mutation paths, not by this read.
    #[must_use]
    pub fn retained_receipt_count(&self) -> usize {
        self.inner
            .lock()
            .expect("control lockable")
            .scopes
            .values()
            .map(|scope| scope.receipts.len())
            .sum()
    }
}
