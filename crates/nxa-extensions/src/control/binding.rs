use super::*;

impl ExtensionControl {
    /// Validate the grant for one operation without consuming quota or
    /// touching a session. Unknown tokens, wrong installations, revocations
    /// and expired grants all fail closed with stable error kinds.
    pub fn authorize(
        &self,
        token: &str,
        installation: &str,
        operation: Operation,
    ) -> Result<GrantView, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        authorize_locked(&inner, token, installation, operation, now_ms).map(Grant::view)
    }
    /// Bind a newly minted session to an authorized grant before construction.
    /// A failed construction must call `release_session` to refund quota.
    pub fn bind_session(
        &self,
        token: &str,
        installation: &str,
        operation: Operation,
        session: &str,
    ) -> Result<GrantView, ControlError> {
        self.insert_session(token, installation, operation, session)
            .map(|(view, ..)| view)
    }
    /// Reserve a host session and own only this incarnation's quota. Failed
    /// construction and final reclamation both refund through the same Drop.
    pub fn lease_session(
        self: &Arc<Self>,
        token: &str,
        installation: &str,
        operation: Operation,
        session: &str,
    ) -> Result<SessionLease, ControlError> {
        let (view, identity, expires_ms) =
            self.insert_session(token, installation, operation, session)?;
        Ok(SessionLease(ScopedSession {
            control: self.clone(),
            token: token.to_owned(),
            installation: installation.to_owned(),
            operation,
            session: session.to_owned(),
            identity,
            generation: view.generation,
            expires_ms,
        }))
    }
    pub(super) fn insert_session(
        &self,
        token: &str,
        installation: &str,
        operation: Operation,
        session: &str,
    ) -> Result<(GrantView, Arc<()>, u64), ControlError> {
        if !matches!(
            operation,
            Operation::SessionCreate | Operation::SessionRestore
        ) || !valid_id(session)
        {
            return Err(ControlError::Invalid);
        }
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let grant = authorize_mut(&mut inner, token, installation, operation, now_ms)?;
        if grant.sessions.len() >= grant.spec.max_sessions as usize {
            return Err(ControlError::Limit);
        }
        if grant.session_identity(session).is_some() {
            return Err(ControlError::Conflict);
        }
        let identity = Arc::new(());
        grant.sessions.push((session.to_owned(), identity.clone()));
        Ok((grant.view(), identity, grant.spec.expires_ms))
    }
    pub fn release_session(&self, token: &str, session: &str) {
        let mut inner = self.inner.lock().expect("control lockable");
        if let Some(grant) = inner.grants.get_mut(token) {
            grant.unbind(session);
        }
    }
    /// Authorize access to an already owned session. Session IDs never confer
    /// ownership: a sibling principal receives the same generic refusal.
    pub fn authorize_session(
        self: &Arc<Self>,
        token: &str,
        installation: &str,
        operation: Operation,
        session: &str,
    ) -> Result<ScopedSession, ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let grant = authorize_mut(&mut inner, token, installation, operation, now_ms)?;
        let identity = grant
            .session_identity(session)
            .cloned()
            .ok_or(ControlError::Forbidden)?;
        Ok(ScopedSession {
            control: Arc::clone(self),
            token: token.to_owned(),
            installation: installation.to_owned(),
            operation,
            session: session.to_owned(),
            identity,
            expires_ms: grant.spec.expires_ms,
            generation: grant.spec.generation,
        })
    }
}
