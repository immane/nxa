use super::*;

impl ExtensionControl {
    /// Bind a fresh generation to one authenticated host transport. The
    /// transport owns this handle and must drop it on disconnect. Never
    /// select a handle by a connection ID supplied in an incoming frame.
    pub fn issue_connection(
        self: &Arc<Self>,
        spec: GrantSpec,
    ) -> Result<ConnectionGrant, ControlError> {
        // Keep public correlation IDs outside the hexadecimal bearer namespace.
        let connection = format!("peer-{}", &random_token()?[..32]);
        let installation = spec.installation.clone();
        let token = self.issue(spec)?;
        Ok(ConnectionGrant {
            control: self.clone(),
            connection,
            installation,
            token,
        })
    }
    /// Issue an opaque grant token at the current logical clock. Only the
    /// trusted host can call this. Floors and scope metadata commit before a
    /// token is returned in durable mode.
    pub fn issue(&self, spec: GrantSpec) -> Result<String, ControlError> {
        validate_spec(&spec)?;
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        if now_ms >= spec.expires_ms {
            return Err(ControlError::Expired);
        }
        let pair = (spec.principal.clone(), spec.installation.clone());
        let floor = inner.floors.get(&pair).copied().unwrap_or(0);
        if spec.generation <= floor {
            return Err(ControlError::Conflict);
        }
        let scope_key = OperationScope::from_spec(&spec);
        if inner.scopes.contains_key(&scope_key) {
            return Err(ControlError::Conflict);
        }
        if inner.scopes.len() >= MAX_SCOPES {
            return Err(ControlError::Limit);
        }
        if !inner.floors.contains_key(&pair) && inner.floors.len() >= MAX_FLOORS {
            return Err(ControlError::Limit);
        }
        let token = random_token()?;
        inner.floors.insert(pair, spec.generation);
        inner
            .scopes
            .insert(scope_key, ScopeLedger::new(spec.clone()));
        inner.grants.insert(
            token.clone(),
            Grant {
                spec,
                revoked: false,
                sessions: Vec::new(),
                accepted_runs: 0,
                reserved_runs: 0,
            },
        );
        inner.commit()?;
        Ok(token)
    }
    /// Revoke a grant by opaque token while retaining bounded, host-only
    /// inspection state for any already-admitted in-flight request. Unknown
    /// or already-revoked tokens return false.
    pub fn revoke(&self, token: &str) -> bool {
        let mut inner = self.inner.lock().expect("control lockable");
        let Some(grant) = inner.grants.get_mut(token) else {
            return false;
        };
        if grant.revoked {
            return false;
        }
        grant.revoked = true;
        true
    }
    /// Host-only reconciliation view for a live/revoked token.
    pub fn inspect(&self, token: &str) -> Result<GrantInspection, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
        let grant = inner.grants.get(token).ok_or(ControlError::Unauthorized)?;
        let scope = inner.scopes.get(&grant.scope());
        Ok(GrantInspection {
            revoked: grant.revoked,
            accepted_runs: grant.accepted_runs,
            reserved_runs: grant.reserved_runs,
            accepted_operations: scope
                .map(|scope| {
                    scope
                        .receipts
                        .iter()
                        .map(|receipt| {
                            (
                                receipt.operation_id.clone(),
                                receipt_inspection(&receipt.state),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
    /// Return metadata only when token, installation and clock are valid.
    pub fn discover(&self, token: &str, installation: &str) -> Result<GrantView, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let grant = authenticated(&inner, token, installation, now_ms)?;
        Ok(grant.view())
    }
}
