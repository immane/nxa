//! Experimental, host-issued scoped grants for extension clients.
//!
//! This module is not enabled by the server binary. A trusted host installs a
//! registry on `Server` and issues grants from the same process; no HTTP route
//! can mint or revoke them. Grants and receipts are deliberately in memory:
//! restart invalidates all authority, and a host must use a new generation
//! before issuing equivalent scopes again.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub const TOKEN_BYTES: usize = 32;
pub const MAX_ID_BYTES: usize = 64;
pub const MAX_RECEIPTS: usize = 32;
pub const MAX_RECEIPT_BYTES: usize = 128 * 1024;
pub const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
pub const RECEIPT_TTL_MS: u64 = 10 * 60 * 1000;

/// A closed operation vocabulary. Parsing rejects unknown names.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Operation {
    SessionCreate,
    RunSubmit,
    RunCancel,
    RunSnapshot,
}

impl Operation {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "session.create" => Some(Self::SessionCreate),
            "run.submit" => Some(Self::RunSubmit),
            "run.cancel" => Some(Self::RunCancel),
            "run.snapshot" => Some(Self::RunSnapshot),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionCreate => "session.create",
            Self::RunSubmit => "run.submit",
            Self::RunCancel => "run.cancel",
            Self::RunSnapshot => "run.snapshot",
        }
    }
}

/// Host-supplied scope for one installation in one project.
#[derive(Clone, Debug)]
pub struct GrantSpec {
    pub principal: String,
    pub installation: String,
    pub generation: u64,
    pub project: String,
    pub models: Vec<String>,
    pub operations: BTreeSet<Operation>,
    pub max_sessions: u32,
    pub max_runs: u32,
    pub expires_ms: u64,
}

/// Safe metadata returned by validation. It never contains the grant secret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantView {
    pub principal: String,
    pub generation: u64,
    pub project: String,
    pub models: Vec<String>,
    pub read_only: bool,
    pub operations: Vec<&'static str>,
    pub max_sessions: u32,
    pub max_runs: u32,
    pub accepted_runs: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlError {
    Invalid,
    Unauthorized,
    Expired,
    Forbidden,
    Limit,
    Conflict,
}

struct Grant {
    spec: GrantSpec,
    revoked: bool,
    sessions: BTreeSet<String>,
    accepted_runs: u32,
    reserved_runs: u32,
}

impl Grant {
    fn view(&self) -> GrantView {
        GrantView {
            principal: self.spec.principal.clone(),
            generation: self.spec.generation,
            project: self.spec.project.clone(),
            models: self.spec.models.clone(),
            read_only: true,
            operations: self
                .spec
                .operations
                .iter()
                .map(|operation| operation.as_str())
                .collect(),
            max_sessions: self.spec.max_sessions,
            max_runs: self.spec.max_runs,
            accepted_runs: self.accepted_runs,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ReceiptKey {
    principal: String,
    installation: String,
    generation: u64,
    operation_id: String,
}

#[derive(Clone, Debug)]
enum ReceiptState {
    Pending,
    Finished { status: u16, body: Vec<u8> },
    Expired,
}

#[derive(Clone, Debug)]
struct Receipt {
    signature: Vec<u8>,
    created_ms: u64,
    state: ReceiptState,
}

struct Inner {
    grants: HashMap<String, Grant>,
    issued: HashSet<(String, String, u64)>,
    receipts: Vec<(ReceiptKey, Receipt)>,
    now_ms: u64,
}

/// In-memory authority ledger with an explicit logical clock supplied by its
/// trusted host. A single mutex serializes issuance, revocation and dispatch
/// reservations so no caller can race a generation change unnoticed.
pub struct ExtensionControl {
    inner: Mutex<Inner>,
}

impl Default for ExtensionControl {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtensionControl {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                grants: HashMap::new(),
                issued: HashSet::new(),
                receipts: Vec::new(),
                now_ms: 0,
            }),
        }
    }

    /// Logical time used by the installed server adapter. Tests advance it
    /// explicitly; no wall-clock dependence enters grant decisions.
    pub fn set_now(&self, now_ms: u64) {
        self.inner.lock().expect("control lockable").now_ms = now_ms;
    }

    #[must_use]
    pub fn now_ms(&self) -> u64 {
        self.inner.lock().expect("control lockable").now_ms
    }

    /// Issue an opaque grant token. Only the trusted host can call this.
    pub fn issue(&self, spec: GrantSpec, now_ms: u64) -> Result<String, ControlError> {
        validate_spec(&spec)?;
        if now_ms >= spec.expires_ms {
            return Err(ControlError::Expired);
        }
        let mut inner = self.inner.lock().expect("control lockable");
        let scope = (
            spec.principal.clone(),
            spec.installation.clone(),
            spec.generation,
        );
        // A revoked or expired generation is never reissued in this ledger:
        // receipts are keyed by it and must not become replayable under a
        // newly minted token.
        if !inner.issued.insert(scope) {
            return Err(ControlError::Conflict);
        }
        let token = random_token()?;
        inner.grants.insert(
            token.clone(),
            Grant {
                spec,
                revoked: false,
                sessions: BTreeSet::new(),
                accepted_runs: 0,
                reserved_runs: 0,
            },
        );
        Ok(token)
    }

    /// Revoke a grant by opaque token. Unknown tokens return false.
    pub fn revoke(&self, token: &str) -> bool {
        let mut inner = self.inner.lock().expect("control lockable");
        inner.grants.remove(token).is_some()
    }

    /// Return metadata only when token, installation and clock are valid.
    pub fn discover(
        &self,
        token: &str,
        installation: &str,
        now_ms: u64,
    ) -> Result<GrantView, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
        let grant = authenticated(&inner, token, installation, now_ms)?;
        Ok(grant.view())
    }

    /// Validate the grant for one operation without consuming quota or
    /// touching a session. Unknown tokens, wrong installations, revocations
    /// and expired grants all fail closed with stable error kinds.
    pub fn authorize(
        &self,
        token: &str,
        installation: &str,
        operation: Operation,
        now_ms: u64,
    ) -> Result<GrantView, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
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
        now_ms: u64,
    ) -> Result<GrantView, ControlError> {
        if operation != Operation::SessionCreate || !valid_id(session) {
            return Err(ControlError::Invalid);
        }
        let mut inner = self.inner.lock().expect("control lockable");
        let grant = authorize_mut(&mut inner, token, installation, operation, now_ms)?;
        if grant.sessions.len() >= grant.spec.max_sessions as usize {
            return Err(ControlError::Limit);
        }
        if grant.sessions.contains(session) {
            return Err(ControlError::Conflict);
        }
        grant.sessions.insert(session.to_owned());
        Ok(grant.view())
    }

    pub fn release_session(&self, token: &str, session: &str) {
        let mut inner = self.inner.lock().expect("control lockable");
        if let Some(grant) = inner.grants.get_mut(token) {
            grant.sessions.remove(session);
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
        now_ms: u64,
    ) -> Result<ScopedSession, ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        let grant = authorize_mut(&mut inner, token, installation, operation, now_ms)?;
        if !grant.sessions.contains(session) {
            return Err(ControlError::Forbidden);
        }
        let expires_ms = grant.spec.expires_ms;
        Ok(ScopedSession {
            control: Arc::clone(self),
            token: token.to_owned(),
            installation: installation.to_owned(),
            operation,
            session: session.to_owned(),
            expires_ms,
        })
    }

    pub fn begin_operation(
        self: &Arc<Self>,
        view: &GrantView,
        installation: &str,
        operation_id: &str,
        signature: &[u8],
        now_ms: u64,
    ) -> Result<OperationReceipt, ControlError> {
        if !valid_id(operation_id) || signature.is_empty() || signature.len() > MAX_SIGNATURE_BYTES
        {
            return Err(ControlError::Invalid);
        }
        let mut inner = self.inner.lock().expect("control lockable");
        expire_receipts(&mut inner, now_ms);
        let key = ReceiptKey {
            principal: view.principal.clone(),
            installation: installation.to_owned(),
            generation: view.generation,
            operation_id: operation_id.to_owned(),
        };
        if let Some((_, receipt)) = inner.receipts.iter().find(|(entry, _)| entry == &key) {
            if receipt.signature != signature {
                return Err(ControlError::Conflict);
            }
            return match &receipt.state {
                ReceiptState::Finished { status, body } => Ok(OperationReceipt::Replay {
                    status: *status,
                    body: body.clone(),
                }),
                ReceiptState::Pending => Err(ControlError::Conflict),
                ReceiptState::Expired => Err(ControlError::Expired),
            };
        }
        if inner.receipts.len() >= MAX_RECEIPTS
            || receipt_bytes(&inner) + signature.len() + 512 > MAX_RECEIPT_BYTES
        {
            return Err(ControlError::Limit);
        }
        inner.receipts.push((
            key,
            Receipt {
                signature: signature.to_vec(),
                created_ms: now_ms,
                state: ReceiptState::Pending,
            },
        ));
        Ok(OperationReceipt::Reserved(ReceiptHandle {
            key: ReceiptKey {
                principal: view.principal.clone(),
                installation: installation.to_owned(),
                generation: view.generation,
                operation_id: operation_id.to_owned(),
            },
            control: Arc::clone(self),
        }))
    }

    fn finish_operation(
        &self,
        key: &ReceiptKey,
        result: Option<(u16, Vec<u8>)>,
    ) -> Result<(), ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        let Some((_, receipt)) = inner.receipts.iter_mut().find(|(entry, _)| entry == key) else {
            return Err(ControlError::Conflict);
        };
        receipt.state = match result {
            Some((status, body)) => ReceiptState::Finished { status, body },
            None => {
                inner.receipts.retain(|(entry, _)| entry != key);
                return Ok(());
            }
        };
        Ok(())
    }

    /// Reserve one accepted run before runtime admission. Refused submissions
    /// drop the ticket without spending quota; accepted submissions commit it.
    pub fn reserve_run(
        self: &Arc<Self>,
        scoped: &ScopedSession,
        now_ms: u64,
    ) -> Result<RunReservation, ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        let grant = authorize_mut(
            &mut inner,
            &scoped.token,
            &scoped.installation,
            Operation::RunSubmit,
            now_ms,
        )?;
        if grant.spec.expires_ms != scoped.expires_ms || !grant.sessions.contains(&scoped.session) {
            return Err(ControlError::Unauthorized);
        }
        if grant.accepted_runs.saturating_add(grant.reserved_runs) >= grant.spec.max_runs {
            return Err(ControlError::Limit);
        }
        grant.reserved_runs += 1;
        Ok(RunReservation {
            control: Arc::clone(self),
            token: scoped.token.clone(),
            session: scoped.session.clone(),
            committed: false,
        })
    }

    /// Approximate serialized bytes retained for receipts; includes keys,
    /// signatures and buffered responses.
    #[must_use]
    pub fn retained_receipt_count(&self) -> usize {
        self.inner.lock().expect("control lockable").receipts.len()
    }
}

/// An owned session handle that revalidates token, installation, operation,
/// clock and ownership on demand.
pub struct ScopedSession {
    control: Arc<ExtensionControl>,
    token: String,
    installation: String,
    operation: Operation,
    session: String,
    expires_ms: u64,
}

impl ScopedSession {
    pub fn recheck(&self, now_ms: u64) -> Result<(), ControlError> {
        let inner = self.control.inner.lock().expect("control lockable");
        let grant = authorize_locked(
            &inner,
            &self.token,
            &self.installation,
            self.operation,
            now_ms,
        )?;
        if grant.spec.expires_ms != self.expires_ms || !grant.sessions.contains(&self.session) {
            return Err(ControlError::Forbidden);
        }
        Ok(())
    }

    #[must_use]
    pub fn session(&self) -> &str {
        &self.session
    }

    #[must_use]
    pub fn operation(&self) -> Operation {
        self.operation
    }
}

/// Committed run quota reservation. Dropping without `commit` refunds it.
pub struct RunReservation {
    control: Arc<ExtensionControl>,
    token: String,
    session: String,
    committed: bool,
}

impl RunReservation {
    pub fn commit(&mut self, now_ms: u64) -> Result<(), ControlError> {
        if self.committed {
            return Err(ControlError::Conflict);
        }
        let mut inner = self.control.inner.lock().expect("control lockable");
        let Some(grant) = inner.grants.get_mut(&self.token) else {
            return Err(ControlError::Unauthorized);
        };
        if grant.revoked
            || now_ms >= grant.spec.expires_ms
            || !grant.sessions.contains(&self.session)
        {
            return Err(ControlError::Expired);
        }
        grant.reserved_runs = grant.reserved_runs.saturating_sub(1);
        grant.accepted_runs += 1;
        self.committed = true;
        Ok(())
    }

    /// Refund a committed quota after a refused/failed submission that
    /// provably never minted a run.
    pub fn rollback(mut self) {
        if !self.committed {
            return;
        }
        let mut inner = self.control.inner.lock().expect("control lockable");
        if let Some(grant) = inner.grants.get_mut(&self.token) {
            grant.accepted_runs = grant.accepted_runs.saturating_sub(1);
        }
        self.committed = false;
    }
}

impl Drop for RunReservation {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut inner = self.control.inner.lock().expect("control lockable");
        if let Some(grant) = inner.grants.get_mut(&self.token) {
            grant.reserved_runs = grant.reserved_runs.saturating_sub(1);
        }
    }
}

/// Result of reserving an operation ID before dispatch.
pub enum OperationReceipt {
    Replay { status: u16, body: Vec<u8> },
    Reserved(ReceiptHandle),
}

/// Pending receipt; dropping without completion removes it, so a refused
/// pre-dispatch operation is retryable only under a fresh valid request.
pub struct ReceiptHandle {
    key: ReceiptKey,
    control: Arc<ExtensionControl>,
}

impl ReceiptHandle {
    pub fn finish(self, result: Option<(u16, Vec<u8>)>) {
        let _ = self.control.finish_operation(&self.key, result);
    }
}

fn random_token() -> Result<String, ControlError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    for chunk in bytes.chunks_mut(16) {
        let part = crate::server::session_entropy().map_err(|_| ControlError::Unauthorized)?;
        chunk.copy_from_slice(&part[..chunk.len()]);
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn validate_spec(spec: &GrantSpec) -> Result<(), ControlError> {
    if !valid_id(&spec.principal)
        || spec.installation.len() != 64
        || !spec
            .installation
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || !valid_id(&spec.project)
        || spec.models.is_empty()
        || spec.models.len() > 16
        || !spec.models.iter().all(|model| valid_id(model))
        || spec.operations.is_empty()
        || spec.max_sessions == 0
        || spec.max_sessions > 32
        || spec.max_runs == 0
        || spec.max_runs > 128
        || spec.expires_ms == 0
    {
        return Err(ControlError::Invalid);
    }
    Ok(())
}

fn authenticated<'a>(
    inner: &'a Inner,
    token: &str,
    installation: &str,
    now_ms: u64,
) -> Result<&'a Grant, ControlError> {
    let grant = inner.grants.get(token).ok_or(ControlError::Unauthorized)?;
    if grant.revoked || grant.spec.installation != installation {
        return Err(ControlError::Unauthorized);
    }
    if now_ms >= grant.spec.expires_ms {
        return Err(ControlError::Expired);
    }
    Ok(grant)
}

fn authorize_locked<'a>(
    inner: &'a Inner,
    token: &str,
    installation: &str,
    operation: Operation,
    now_ms: u64,
) -> Result<&'a Grant, ControlError> {
    let grant = authenticated(inner, token, installation, now_ms)?;
    if !grant.spec.operations.contains(&operation) {
        return Err(ControlError::Forbidden);
    }
    Ok(grant)
}

fn authorize_mut<'a>(
    inner: &'a mut Inner,
    token: &str,
    installation: &str,
    operation: Operation,
    now_ms: u64,
) -> Result<&'a mut Grant, ControlError> {
    if !inner.grants.contains_key(token) {
        return Err(ControlError::Unauthorized);
    }
    // Validate through shared logic before taking a mutable borrow.
    authorize_locked(inner, token, installation, operation, now_ms)?;
    Ok(inner.grants.get_mut(token).expect("validated grant exists"))
}

fn expire_receipts(inner: &mut Inner, now_ms: u64) {
    for (_, receipt) in &mut inner.receipts {
        if now_ms >= receipt.created_ms.saturating_add(RECEIPT_TTL_MS)
            && matches!(receipt.state, ReceiptState::Finished { .. })
        {
            receipt.state = ReceiptState::Expired;
        }
    }
}

fn receipt_bytes(inner: &Inner) -> usize {
    inner
        .receipts
        .iter()
        .map(|(key, receipt)| {
            key.principal.len()
                + key.installation.len()
                + key.operation_id.len()
                + receipt.signature.len()
                + match &receipt.state {
                    ReceiptState::Pending | ReceiptState::Expired => 0,
                    ReceiptState::Finished { body, .. } => body.len(),
                }
                + 64
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(now: u64) -> GrantSpec {
        GrantSpec {
            principal: "planner".into(),
            installation: "a".repeat(64),
            generation: 1,
            project: "project-a".into(),
            models: vec!["model-a".into()],
            operations: BTreeSet::from([
                Operation::SessionCreate,
                Operation::RunSubmit,
                Operation::RunCancel,
                Operation::RunSnapshot,
            ]),
            max_sessions: 1,
            max_runs: 2,
            expires_ms: now + 100,
        }
    }

    fn installation() -> String {
        "a".repeat(64)
    }

    #[test]
    fn grants_bind_installation_generation_expiry_and_revocation() {
        let control = Arc::new(ExtensionControl::new());
        let token = control.issue(spec(10), 10).unwrap();
        assert!(matches!(
            control.discover(&token, &"b".repeat(64), 10),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            control.discover(&token, &installation(), 110),
            Err(ControlError::Expired)
        ));
        assert_eq!(
            control
                .discover(&token, &installation(), 109)
                .unwrap()
                .generation,
            1
        );
        assert!(
            control
                .issue(
                    GrantSpec {
                        generation: 2,
                        ..spec(10)
                    },
                    10
                )
                .is_ok()
        );
        assert!(matches!(
            control.issue(spec(10), 10),
            Err(ControlError::Conflict)
        ));
        assert!(control.revoke(&token));
        assert!(matches!(
            control.issue(spec(10), 10),
            Err(ControlError::Conflict)
        ));
        assert!(matches!(
            control.discover(&token, &installation(), 10),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            control.authorize(&token, &installation(), Operation::RunSubmit, 10),
            Err(ControlError::Unauthorized)
        ));
    }

    #[test]
    fn the_closed_matrix_rejects_absent_operations_and_expired_scopes() {
        let control = Arc::new(ExtensionControl::new());
        let token = control
            .issue(
                GrantSpec {
                    operations: BTreeSet::from([Operation::RunSnapshot]),
                    ..spec(0)
                },
                0,
            )
            .unwrap();
        assert!(
            control
                .authorize(&token, &installation(), Operation::RunSnapshot, 99)
                .is_ok()
        );
        assert!(matches!(
            control.authorize(&token, &installation(), Operation::RunCancel, 99),
            Err(ControlError::Forbidden)
        ));
        assert!(matches!(
            control.authorize(&token, &installation(), Operation::RunSnapshot, 100),
            Err(ControlError::Expired)
        ));
        assert!(Operation::parse("approval.decide").is_none());
        assert!(Operation::parse("run.*").is_none());
    }

    #[test]
    fn session_ownership_is_separate_from_identity_and_quota_is_reserved() {
        let control = Arc::new(ExtensionControl::new());
        let first = control.issue(spec(0), 0).unwrap();
        let second = control
            .issue(
                GrantSpec {
                    principal: "planner-two".into(),
                    ..spec(0)
                },
                0,
            )
            .unwrap();
        control
            .bind_session(
                &first,
                &installation(),
                Operation::SessionCreate,
                "session-one",
                0,
            )
            .unwrap();
        assert!(matches!(
            control.bind_session(
                &first,
                &installation(),
                Operation::SessionCreate,
                "session-two",
                0
            ),
            Err(ControlError::Limit)
        ));
        assert!(matches!(
            control.authorize_session(
                &first,
                &installation(),
                Operation::RunSubmit,
                "session-two",
                0
            ),
            Err(ControlError::Forbidden)
        ));
        assert!(matches!(
            control.authorize_session(
                &second,
                &installation(),
                Operation::RunSubmit,
                "session-one",
                0
            ),
            Err(ControlError::Forbidden)
        ));
        let scoped = control
            .authorize_session(
                &first,
                &installation(),
                Operation::RunSubmit,
                "session-one",
                0,
            )
            .unwrap();
        let mut one = control.reserve_run(&scoped, 0).unwrap();
        let mut two = control.reserve_run(&scoped, 0).unwrap();
        assert!(matches!(
            control.reserve_run(&scoped, 0),
            Err(ControlError::Limit)
        ));
        one.commit(0).unwrap();
        two.commit(0).unwrap();
        assert!(matches!(
            control.reserve_run(&scoped, 0),
            Err(ControlError::Limit)
        ));
        assert_eq!(
            control
                .discover(&first, &installation(), 0)
                .unwrap()
                .accepted_runs,
            2
        );
    }

    #[test]
    fn revocation_before_commit_refunds_and_prevents_recheck() {
        let control = Arc::new(ExtensionControl::new());
        let token = control.issue(spec(0), 0).unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
                0,
            )
            .unwrap();
        let scoped = control
            .authorize_session(
                &token,
                &installation(),
                Operation::RunSubmit,
                "session-one",
                0,
            )
            .unwrap();
        let mut reservation = control.reserve_run(&scoped, 0).unwrap();
        assert!(control.revoke(&token));
        assert!(matches!(
            reservation.commit(0),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(scoped.recheck(0), Err(ControlError::Unauthorized)));
    }

    #[test]
    fn receipts_replay_exact_requests_conflict_on_change_and_bound_retention() {
        let control = Arc::new(ExtensionControl::new());
        let view = GrantView {
            principal: "planner".into(),
            generation: 1,
            project: "project-a".into(),
            models: vec!["model-a".into()],
            read_only: true,
            operations: vec!["run.submit"],
            max_sessions: 1,
            max_runs: 1,
            accepted_runs: 0,
        };
        let Ok(OperationReceipt::Reserved(ticket)) =
            control.begin_operation(&view, &installation(), "op-1", b"same", 0)
        else {
            panic!("fresh receipt");
        };
        assert!(matches!(
            control.begin_operation(&view, &installation(), "op-1", b"same", 0),
            Err(ControlError::Conflict)
        ));
        assert!(matches!(
            control.begin_operation(&view, &installation(), "op-1", b"changed", 0),
            Err(ControlError::Conflict)
        ));
        ticket.finish(Some((201, b"ok".to_vec())));
        assert!(matches!(
            control.begin_operation(&view, &installation(), "op-1", b"same", 1),
            Ok(OperationReceipt::Replay { status: 201, .. })
        ));
        assert!(matches!(
            control.begin_operation(&view, &installation(), "op-1", b"same", RECEIPT_TTL_MS - 1),
            Ok(OperationReceipt::Replay { .. })
        ));
        assert!(matches!(
            control.begin_operation(&view, &installation(), "op-1", b"same", RECEIPT_TTL_MS),
            Err(ControlError::Expired)
        ));
        for index in 2..=MAX_RECEIPTS {
            let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
                &view,
                &installation(),
                &format!("op-{index}"),
                b"x",
                index as u64,
            ) else {
                panic!("within budget");
            };
            ticket.finish(Some((201, vec![b'a'; 256])));
        }
        assert!(matches!(
            control.begin_operation(&view, &installation(), "op-after-limit", b"new", 100),
            Err(ControlError::Limit)
        ));
        assert!(matches!(
            control.begin_operation(&view, &installation(), "op-1", b"same", 200),
            Err(ControlError::Expired)
        ));
    }
}
