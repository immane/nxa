//! Experimental, host-issued scoped grants for extension clients.
//!
//! This module is not enabled by the server binary. A trusted host installs a
//! registry on `Server` and issues grants from the same process; no HTTP route
//! can mint or revoke them. Grants are deliberately in memory: restart
//! invalidates all authority and a host must use a new generation. Receipts
//! can optionally be backed by a host-selected private durable ledger.

mod binding;
mod connection;
mod correlation;
mod operation;
mod replay;
mod scope;

mod ledger;
pub(crate) use ledger::sha256;
use ledger::*;
pub use ledger::{normalized_request, operation_digest};
mod validation;
use validation::*;

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

pub const TOKEN_BYTES: usize = 32;
pub const MAX_ID_BYTES: usize = 64;
pub const MAX_RECEIPTS: usize = 32;
pub const MAX_SCOPE_BYTES: usize = 128 * 1024;
pub const MAX_RECEIPT_BYTES: usize = MAX_SCOPE_BYTES;
pub const MAX_SCOPES: usize = 32;
pub const MAX_FLOORS: usize = 128;
pub const MAX_GRANT_RUNS: u32 = 128;
pub const MAX_LEDGER_BYTES: usize = 1024 * 1024;
pub const MAX_NORMALIZED_BYTES: usize = 128 * 1024;
/// Reserved headroom for a pending receipt's complete correlation IDs and a
/// bounded adapter response before the correlation checkpoint or finish.
const RECEIPT_CORRELATION_RESERVE: usize = 128;
const RECEIPT_RESPONSE_RESERVE: usize = 512;
pub const RECEIPT_TTL_MS: u64 = 10 * 60 * 1000;
/// Fixed-size per-scope tombstone filter for operation IDs whose receipts
/// aged out. A hit refuses work; false positives fail closed and never allow
/// an expired ID to dispatch again.
const EXPIRED_OPERATION_BITS: usize = 4_096;
const EXPIRED_OPERATION_BYTES: usize = EXPIRED_OPERATION_BITS / 8;
static TEMP_NONCE: AtomicU64 = AtomicU64::new(0);

/// A closed operation vocabulary. Parsing rejects unknown names.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Operation {
    SessionCreate,
    SessionList,
    SessionInspect,
    SessionHistory,
    HistoryRewind,
    SessionClose,
    RunSubmit,
    RunCancel,
    RunSnapshot,
    RunObserve,
    RunLifecycle,
    QueueAdd,
    RunSteer,
    SessionRestore,
    ReceiptRead,
}

impl Operation {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "session.create" => Some(Self::SessionCreate),
            "session.list" => Some(Self::SessionList),
            "session.inspect" => Some(Self::SessionInspect),
            "session.history" => Some(Self::SessionHistory),
            "history.rewind" => Some(Self::HistoryRewind),
            "session.close" => Some(Self::SessionClose),
            "run.submit" => Some(Self::RunSubmit),
            "run.cancel" => Some(Self::RunCancel),
            "run.snapshot" => Some(Self::RunSnapshot),
            "run.observe" => Some(Self::RunObserve),
            "run.lifecycle.v1" => Some(Self::RunLifecycle),
            "queue.add" => Some(Self::QueueAdd),
            "run.steer" => Some(Self::RunSteer),
            "session.restore" => Some(Self::SessionRestore),
            "receipt.read" => Some(Self::ReceiptRead),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionCreate => "session.create",
            Self::SessionList => "session.list",
            Self::SessionInspect => "session.inspect",
            Self::SessionHistory => "session.history",
            Self::HistoryRewind => "history.rewind",
            Self::SessionClose => "session.close",
            Self::RunSubmit => "run.submit",
            Self::RunCancel => "run.cancel",
            Self::RunSnapshot => "run.snapshot",
            Self::RunObserve => "run.observe",
            Self::RunLifecycle => "run.lifecycle.v1",
            Self::QueueAdd => "queue.add",
            Self::RunSteer => "run.steer",
            Self::SessionRestore => "session.restore",
            Self::ReceiptRead => "receipt.read",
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
    Storage,
}

/// The durable boundary of one extension scope.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct OperationScope {
    pub principal: String,
    pub installation: String,
    pub generation: u64,
}

impl OperationScope {
    fn from_spec(spec: &GrantSpec) -> Self {
        Self {
            principal: spec.principal.clone(),
            installation: spec.installation.clone(),
            generation: spec.generation,
        }
    }
}

/// Bounded opaque correlation recorded with a receipt.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OperationCorrelation {
    pub session: Option<String>,
    pub run: Option<String>,
}

/// Closed host reconciliation outcomes for an interrupted operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReconcileOutcome {
    NoEffect,
    ObservedEffect,
    Unknown,
}

impl ReconcileOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::NoEffect => "no_effect",
            Self::ObservedEffect => "observed_effect",
            Self::Unknown => "unknown",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "no_effect" => Some(Self::NoEffect),
            "observed_effect" => Some(Self::ObservedEffect),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

struct ExpiredOperations {
    bits: [u8; EXPIRED_OPERATION_BYTES],
}

impl Default for ExpiredOperations {
    fn default() -> Self {
        Self {
            bits: [0; EXPIRED_OPERATION_BYTES],
        }
    }
}

impl ExpiredOperations {
    fn indexes(operation_id: &str) -> [usize; 3] {
        fn fnv1a(bytes: &[u8], seed: u64) -> u64 {
            let mut hash = 0xcbf2_9ce4_8422_2325u64 ^ seed;
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            hash
        }
        let first = fnv1a(operation_id.as_bytes(), 0);
        let second = fnv1a(operation_id.as_bytes(), 0x9e37_79b9_7f4a_7c15) | 1;
        std::array::from_fn(|index| {
            (first.wrapping_add((index as u64).wrapping_mul(second))
                % EXPIRED_OPERATION_BITS as u64) as usize
        })
    }

    fn mark(&mut self, operation_id: &str) {
        for index in Self::indexes(operation_id) {
            self.bits[index / 8] |= 1 << (index % 8);
        }
    }

    fn contains(&self, operation_id: &str) -> bool {
        Self::indexes(operation_id)
            .iter()
            .all(|index| self.bits[index / 8] & (1 << (index % 8)) != 0)
    }

    fn to_hex(&self) -> String {
        hex_encode(&self.bits)
    }

    fn from_hex(value: &str) -> Result<Self, ControlError> {
        let bytes = hex_decode(value, EXPIRED_OPERATION_BYTES)?;
        let mut filter = Self::default();
        filter.bits.copy_from_slice(&bytes);
        Ok(filter)
    }
}

#[derive(Clone, Debug)]
enum ReceiptState {
    Pending,
    Finished { status: u16, body: Vec<u8> },
    Interrupted,
    Reconciled { outcome: ReconcileOutcome },
}

#[derive(Clone, Debug)]
struct Receipt {
    // Process-local proof, never reconstructed from a durable session ID.
    live_target: Option<Arc<()>>,
    live_operation: Option<Operation>,
    operation_id: String,
    digest: [u8; 32],
    created_ms: u64,
    resolved_ms: Option<u64>,
    state: ReceiptState,
    correlation: OperationCorrelation,
}

impl Receipt {
    fn receipt_bytes(&self) -> usize {
        receipt_bytes_for(
            &self.operation_id,
            &self.digest,
            &self.correlation,
            &self.state,
        )
    }
}

struct Grant {
    spec: GrantSpec,
    revoked: bool,
    // Each bind gets a fresh identity so handles from a released binding
    // cannot match a replacement that reuses the same session ID.
    // Grant validation caps this unordered list at 32 bindings.
    sessions: Vec<(String, Arc<()>)>,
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

    fn scope(&self) -> OperationScope {
        OperationScope::from_spec(&self.spec)
    }

    fn session_identity(&self, session: &str) -> Option<&Arc<()>> {
        self.sessions
            .iter()
            .find(|(id, _)| id == session)
            .map(|(_, identity)| identity)
    }

    fn session_matches(&self, session: &str, identity: &Arc<()>) -> bool {
        self.session_identity(session)
            .is_some_and(|bound| Arc::ptr_eq(bound, identity))
    }

    fn unbind(&mut self, session: &str) {
        if let Some(index) = self.sessions.iter().position(|(id, _)| id == session) {
            self.sessions.swap_remove(index);
        }
    }
}

struct ScopeLedger {
    spec: GrantSpec,
    receipts: Vec<Receipt>,
    expired_operations: ExpiredOperations,
    // The durable replay filter can have false positives and carries no
    // session identity. It cannot authorize a scoped disclosure.
    recent_expirations: std::collections::VecDeque<(String, String)>,
}

impl ScopeLedger {
    fn new(spec: GrantSpec) -> Self {
        Self {
            spec,
            receipts: Vec::new(),
            expired_operations: ExpiredOperations::default(),
            recent_expirations: Default::default(),
        }
    }

    fn expire_receipts(&mut self, now_ms: u64) -> bool {
        let mut retained = Vec::with_capacity(self.receipts.len());
        let mut changed = false;
        for receipt in self.receipts.drain(..) {
            let resolved = matches!(
                receipt.state,
                ReceiptState::Finished { .. } | ReceiptState::Reconciled { .. }
            );
            let expired = resolved
                && receipt.resolved_ms.is_some_and(|resolved_ms| {
                    now_ms >= resolved_ms.saturating_add(RECEIPT_TTL_MS)
                });
            if expired {
                self.expired_operations.mark(&receipt.operation_id);
                if let Some(session) = receipt.correlation.session {
                    if self.recent_expirations.len() == MAX_RECEIPTS {
                        self.recent_expirations.pop_front();
                    }
                    self.recent_expirations
                        .push_back((session, receipt.operation_id));
                }
                changed = true;
            } else {
                retained.push(receipt);
            }
        }
        self.receipts = retained;
        changed
    }

    fn receipt_bytes(&self) -> usize {
        self.receipts.iter().map(Receipt::receipt_bytes).sum()
    }

    fn inspection(&self, operation_id: &str) -> Option<OperationInspection> {
        self.receipts
            .iter()
            .find(|receipt| receipt.operation_id == operation_id)
            .map(|receipt| OperationInspection {
                scope: OperationScope::from_spec(&self.spec),
                operation_id: receipt.operation_id.clone(),
                state: receipt_inspection(&receipt.state),
                created_ms: receipt.created_ms,
                resolved_ms: receipt.resolved_ms,
                correlation: receipt.correlation.clone(),
            })
    }
}

struct LedgerStore {
    directory: PathBuf,
    lock_path: PathBuf,
    _lock: File,
}

impl Drop for LedgerStore {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let (Ok(open), Ok(path)) =
                (self._lock.metadata(), fs::symlink_metadata(&self.lock_path))
                && path.file_type().is_file()
                && open.dev() == path.dev()
                && open.ino() == path.ino()
            {
                let _ = fs::remove_file(&self.lock_path);
            }
        }
    }
}

#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WriteFailure {
    Temp,
    FileSync,
    Rename,
    DirSync,
}

struct Inner {
    grants: HashMap<String, Grant>,
    floors: HashMap<(String, String), u64>,
    scopes: HashMap<OperationScope, ScopeLedger>,
    now_ms: u64,
    clock_high_water_ms: u64,
    store: Option<LedgerStore>,
    degraded: bool,
    #[cfg(any(test, feature = "test-hooks"))]
    fail_write: Option<WriteFailure>,
    #[cfg(any(test, feature = "test-hooks"))]
    write_attempts: usize,
    #[cfg(any(test, feature = "test-hooks"))]
    fail_write_at: Option<(usize, WriteFailure)>,
}

/// Safe state available to the trusted host for reconciliation. It never
/// exposes signatures, response bodies, or grant secrets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReceiptInspection {
    Pending,
    Finished { status: u16 },
    Interrupted,
    Reconciled { outcome: ReconcileOutcome },
    Expired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationInspection {
    pub scope: OperationScope,
    pub operation_id: String,
    pub state: ReceiptInspection,
    pub created_ms: u64,
    pub resolved_ms: Option<u64>,
    pub correlation: OperationCorrelation,
}

/// Separately authorized receipt disposition for reconnect. It never carries
/// the original response body, normalized request, credentials or host-only
/// reconciliation authority. Expired entries omit correlation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceiptRead {
    pub state: ReceiptInspection,
    pub correlation: Option<OperationCorrelation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeInspection {
    pub scope: OperationScope,
    pub retired: bool,
    pub project: String,
    pub models: Vec<String>,
    pub allowed_operations: Vec<&'static str>,
    pub operations: Vec<OperationInspection>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantInspection {
    pub revoked: bool,
    pub accepted_runs: u32,
    pub reserved_runs: u32,
    pub accepted_operations: Vec<(String, ReceiptInspection)>,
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

impl ExtensionControl {}

/// Process-local transport owner. Neither the public correlation ID nor a
/// session ID is a credential. Only scoped work, never the owner or its
/// internal bearer, should be handed to asynchronous workers.
pub struct ConnectionGrant {
    control: Arc<ExtensionControl>,
    connection: String,
    installation: String,
    token: String,
}

impl ConnectionGrant {
    #[must_use]
    pub fn connection(&self) -> &str {
        &self.connection
    }

    pub fn discover(&self) -> Result<GrantView, ControlError> {
        self.control.discover(&self.token, &self.installation)
    }

    pub fn lease_session(
        &self,
        operation: Operation,
        session: &str,
    ) -> Result<SessionLease, ControlError> {
        self.control
            .lease_session(&self.token, &self.installation, operation, session)
    }

    pub fn authorize_session(
        &self,
        operation: Operation,
        session: &str,
    ) -> Result<ScopedSession, ControlError> {
        self.control
            .authorize_session(&self.token, &self.installation, operation, session)
    }

    /// Verify a read or observation against the destination transport.
    pub fn check_session(&self, target: &ScopedSession) -> Result<(), ControlError> {
        if !Arc::ptr_eq(&self.control, &target.control) || self.token != target.token {
            return Err(ControlError::Forbidden);
        }
        target.recheck()
    }

    /// Reserve an effect on an already bound session. Recheck the supplied
    /// scope before dispatch and check delivery even for a replay.
    pub fn begin_operation(
        &self,
        target: &ScopedSession,
        operation_id: &str,
        normalized: &[u8],
        run: Option<String>,
    ) -> Result<OperationReceipt, ControlError> {
        self.check_session(target)?;
        let receipt = self.control.begin_operation_correlated_for(
            &self.token,
            &self.installation,
            target.operation,
            operation_id,
            normalized,
            OperationCorrelation {
                session: Some(target.session.clone()),
                run,
            },
            Some(target),
        )?;
        if matches!(receipt, OperationReceipt::Replay { .. }) {
            self.check_delivery(target, operation_id)?;
        }
        Ok(receipt)
    }

    /// An operation response belongs to its original session incarnation.
    pub fn check_delivery(
        &self,
        target: &ScopedSession,
        operation_id: &str,
    ) -> Result<(), ControlError> {
        self.check_session(target)?;
        let original = self.control.delivery_target(
            &self.token,
            &self.installation,
            target.operation,
            operation_id,
        )?;
        if !Arc::ptr_eq(&original, &target.identity) {
            return Err(ControlError::Forbidden);
        }
        Ok(())
    }

    /// Opaque credential for the host-owned synchronous transport that owns
    /// this grant. Never hand it to asynchronous workers, logs or a map keyed
    /// by peer-supplied IDs; dropping this owner revokes it.
    #[must_use]
    pub fn transport_token(&self) -> &str {
        &self.token
    }

    pub fn revoke(&self) -> bool {
        self.control.revoke(&self.token)
    }

    /// The independent disconnect watcher may withdraw this connection
    /// while its synchronous owner is inside a blocking dispatch. It cannot
    /// acquire the transport credential or initiate operations.
    pub fn revoker(&self) -> impl Fn() + Send + Sync + 'static {
        let control = self.control.clone();
        let token = self.token.clone();
        move || {
            control.revoke(&token);
        }
    }
}

impl Drop for ConnectionGrant {
    fn drop(&mut self) {
        self.revoke();
    }
}

pub struct SessionLease(ScopedSession);

impl SessionLease {
    pub fn owns(&self, session: &str, token: Option<&str>) -> bool {
        self.0.session == session
            && token.is_none_or(|token| token == self.0.token)
            && self.0.recheck().is_ok()
    }
}

impl Drop for SessionLease {
    fn drop(&mut self) {
        let scoped = &self.0;
        let mut inner = scoped.control.inner.lock().expect("control lockable");
        if let Some(grant) = inner.grants.get_mut(&scoped.token)
            && grant.session_matches(&scoped.session, &scoped.identity)
        {
            grant.unbind(&scoped.session);
        }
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
    identity: Arc<()>,
    expires_ms: u64,
    generation: u64,
}

impl ScopedSession {
    pub fn recheck(&self) -> Result<(), ControlError> {
        let inner = self.control.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let grant = authorize_locked(
            &inner,
            &self.token,
            &self.installation,
            self.operation,
            now_ms,
        )?;
        if grant.spec.generation != self.generation
            || grant.spec.expires_ms != self.expires_ms
            || !grant.session_matches(&self.session, &self.identity)
        {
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

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Separately authorized receipt lookup for a reconnect. The caller must
    /// hold a live `receipt.read` grant that owns `session`, and `target` names
    /// the exact original principal/installation/generation scope in the same
    /// project. The returned disposition contains only safe state/status and
    /// correlation; it can never replay a response or dispatch work.
    pub fn read_receipt(
        &self,
        target: &OperationScope,
        operation_id: &str,
    ) -> Result<ReceiptRead, ControlError> {
        if self.operation != Operation::ReceiptRead {
            return Err(ControlError::Forbidden);
        }
        if !valid_id(operation_id) {
            return Err(ControlError::Invalid);
        }
        let mut inner = self.control.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let (principal, installation, project, session) = {
            let grant = authorize_locked(
                &inner,
                &self.token,
                &self.installation,
                Operation::ReceiptRead,
                now_ms,
            )?;
            if grant.spec.generation != self.generation
                || grant.spec.expires_ms != self.expires_ms
                || !grant.session_matches(&self.session, &self.identity)
            {
                return Err(ControlError::Forbidden);
            }
            (
                grant.spec.principal.clone(),
                grant.spec.installation.clone(),
                grant.spec.project.clone(),
                self.session.clone(),
            )
        };
        if target.principal != principal || target.installation != installation {
            return Err(ControlError::Forbidden);
        }
        {
            let record = inner.scopes.get(target).ok_or(ControlError::Conflict)?;
            if record.spec.project != project {
                return Err(ControlError::Forbidden);
            }
        }
        if inner.expire_all(now_ms) {
            inner.commit()?;
        }
        let record = inner.scopes.get(target).ok_or(ControlError::Conflict)?;
        if let Some(receipt) = record
            .receipts
            .iter()
            .find(|receipt| receipt.operation_id == operation_id)
        {
            if receipt.correlation.session.as_deref() != Some(session.as_str()) {
                return Err(ControlError::Forbidden);
            }
            return Ok(ReceiptRead {
                state: receipt_inspection(&receipt.state),
                correlation: Some(receipt.correlation.clone()),
            });
        }
        if record
            .recent_expirations
            .iter()
            .any(|(owner, id)| owner == &session && id == operation_id)
        {
            return Ok(ReceiptRead {
                state: ReceiptInspection::Expired,
                correlation: None,
            });
        }
        Err(ControlError::Conflict)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReservationState {
    Reserved,
    Admitted,
    Released,
}

/// Run quota reservation. Admission is a linearization point against
/// revocation and expiry; only an explicit rollback refunds an admitted slot
/// after runtime proves that no run was minted.
pub struct RunReservation {
    control: Arc<ExtensionControl>,
    token: String,
    installation: String,
    session: String,
    identity: Arc<()>,
    state: ReservationState,
}

impl RunReservation {
    pub fn admit(&mut self) -> Result<(), ControlError> {
        if self.state != ReservationState::Reserved {
            return Err(ControlError::Conflict);
        }
        let mut inner = self.control.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
        let (principal, installation, generation) = {
            let grant = inner
                .grants
                .get(&self.token)
                .ok_or(ControlError::Unauthorized)?;
            (
                grant.spec.principal.clone(),
                grant.spec.installation.clone(),
                grant.spec.generation,
            )
        };
        let floor = inner
            .floors
            .get(&(principal, installation.clone()))
            .copied()
            .unwrap_or(0);
        if generation < floor {
            return Err(ControlError::Unauthorized);
        }
        let scope_exists = inner
            .grants
            .get(&self.token)
            .is_some_and(|grant| inner.scopes.contains_key(&grant.scope()));
        if !scope_exists {
            return Err(ControlError::Unauthorized);
        }
        let Some(grant) = inner.grants.get_mut(&self.token) else {
            return Err(ControlError::Unauthorized);
        };
        if grant.revoked || grant.spec.installation != self.installation {
            return Err(ControlError::Unauthorized);
        }
        if now_ms >= grant.spec.expires_ms {
            return Err(ControlError::Expired);
        }
        if !grant.spec.operations.contains(&Operation::RunSubmit)
            || !grant.session_matches(&self.session, &self.identity)
        {
            return Err(ControlError::Forbidden);
        }
        if grant.reserved_runs == 0 {
            return Err(ControlError::Conflict);
        }
        grant.reserved_runs -= 1;
        grant.accepted_runs = grant.accepted_runs.saturating_add(1);
        self.state = ReservationState::Admitted;
        Ok(())
    }

    /// Refund an admitted quota slot after a refused/failed submission that
    /// provably never minted a run.
    pub fn rollback(mut self) {
        if self.state != ReservationState::Admitted {
            return;
        }
        let mut inner = self.control.inner.lock().expect("control lockable");
        // This owned slot is charged to the grant, not the live binding.
        // Rebinding cannot admit stale work, but must not strand its debit.
        if let Some(grant) = inner.grants.get_mut(&self.token) {
            grant.accepted_runs = grant.accepted_runs.saturating_sub(1);
        }
        self.state = ReservationState::Released;
    }
}

impl Drop for RunReservation {
    fn drop(&mut self) {
        if self.state != ReservationState::Reserved {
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

/// Pending receipt. Completion records the buffered response; `None` or a
/// dropped handle records an interrupted state requiring host reconciliation.
/// Neither allows the same operation ID to dispatch again.
pub struct ReceiptHandle {
    token: String,
    operation_id: String,
    control: Arc<ExtensionControl>,
    completed: bool,
}

impl ReceiptHandle {
    /// Durably record a newly minted run correlation while the operation is
    /// still pending, before the finished commit or response.
    pub fn correlate(&mut self, update: OperationCorrelation) -> Result<(), ControlError> {
        self.control
            .correlate_operation(&self.token, &self.operation_id, &update)
    }

    pub fn finish(mut self, result: Option<(u16, Vec<u8>)>) -> Result<(), ControlError> {
        self.completed = true;
        self.control
            .finish_operation(&self.token, &self.operation_id, result)
    }
}

impl Drop for ReceiptHandle {
    fn drop(&mut self) {
        if !self.completed {
            self.control
                .interrupt_operation(&self.token, &self.operation_id);
        }
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
use nxa_windows::random::random_128 as token_entropy;

impl Inner {
    fn ensure_available(&self) -> Result<(), ControlError> {
        if self.degraded {
            Err(ControlError::Storage)
        } else {
            Ok(())
        }
    }

    fn expire_all(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        for scope in self.scopes.values_mut() {
            changed |= scope.expire_receipts(now_ms);
        }
        changed
    }

    fn commit(&mut self) -> Result<(), ControlError> {
        if self.store.is_none() {
            self.clock_high_water_ms = self.clock_high_water_ms.max(self.now_ms);
            return Ok(());
        }
        self.clock_high_water_ms = self.clock_high_water_ms.max(self.now_ms);
        let result = self.serialize_ledger().and_then(|bytes| {
            if bytes.len() > MAX_LEDGER_BYTES {
                return Err(ControlError::Storage);
            }
            let store = self.store.as_ref().ok_or(ControlError::Storage)?;
            #[cfg(any(test, feature = "test-hooks"))]
            {
                self.write_attempts = self.write_attempts.saturating_add(1);
                let fail = if self
                    .fail_write_at
                    .is_some_and(|(attempt, _)| attempt == self.write_attempts)
                {
                    self.fail_write_at.map(|(_, failure)| failure)
                } else {
                    self.fail_write
                };
                store.write(&bytes, fail)
            }
            #[cfg(not(any(test, feature = "test-hooks")))]
            {
                store.write(&bytes)
            }
        });
        if result.is_err() {
            self.degraded = true;
            return Err(ControlError::Storage);
        }
        Ok(())
    }

    fn serialize_ledger(&self) -> Result<Vec<u8>, ControlError> {
        let mut floor_entries: Vec<_> = self.floors.iter().collect();
        floor_entries.sort_unstable_by_key(|(key, _)| *key);
        let floors: Vec<Value> = floor_entries
            .into_iter()
            .map(|((principal, installation), generation)| {
                json!({
                    "principal": principal,
                    "installation": installation,
                    "generation": generation,
                })
            })
            .collect();
        let mut scope_entries: Vec<_> = self.scopes.iter().collect();
        scope_entries.sort_unstable_by_key(|(key, _)| *key);
        let mut scopes = Vec::with_capacity(scope_entries.len());
        for (key, record) in scope_entries {
            let mut receipts: Vec<&Receipt> = record.receipts.iter().collect();
            receipts.sort_unstable_by(|left, right| left.operation_id.cmp(&right.operation_id));
            let operations: Vec<Value> = receipts
                .into_iter()
                .map(|receipt| {
                    let mut value = json!({
                        "id": receipt.operation_id,
                        "digest": hex_encode(&receipt.digest),
                        "created_ms": receipt.created_ms,
                        "correlation": correlation_json(&receipt.correlation),
                    });
                    if let Some(resolved) = receipt.resolved_ms {
                        value["resolved_ms"] = json!(resolved);
                    }
                    match &receipt.state {
                        ReceiptState::Pending => {
                            value["state"] = json!("pending");
                        }
                        ReceiptState::Finished { status, .. } => {
                            value["state"] = json!("finished");
                            value["status"] = json!(status);
                        }
                        ReceiptState::Interrupted => {
                            value["state"] = json!("interrupted");
                        }
                        ReceiptState::Reconciled { outcome } => {
                            value["state"] = json!("reconciled");
                            value["reconcile_outcome"] = json!(outcome.as_str());
                        }
                    }
                    value
                })
                .collect();
            scopes.push(json!({
                "principal": key.principal,
                "installation": key.installation,
                "generation": key.generation,
                "project": record.spec.project,
                "models": record.spec.models,
                "allowed_operations": record.spec.operations.iter().map(|operation| operation.as_str()).collect::<Vec<_>>(),
                "max_sessions": record.spec.max_sessions,
                "max_runs": record.spec.max_runs,
                "expires_ms": record.spec.expires_ms,
                "expired_operations": record.expired_operations.to_hex(),
                "receipts": operations,
            }));
        }
        let document = json!({
            "version": 1,
            "clock_high_water_ms": self.clock_high_water_ms,
            "floors": floors,
            "scopes": scopes,
        });
        serde_json::to_vec(&document).map_err(|_| ControlError::Storage)
    }
}

impl LedgerStore {
    #[cfg(unix)]
    fn write(
        &self,
        bytes: &[u8],
        #[cfg(any(test, feature = "test-hooks"))] fail: Option<WriteFailure>,
    ) -> Result<(), ControlError> {
        use std::os::unix::fs::OpenOptionsExt;

        #[cfg(any(test, feature = "test-hooks"))]
        if matches!(fail, Some(WriteFailure::Temp)) {
            return Err(ControlError::Storage);
        }
        let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let temp = self
            .directory
            .join(format!(".receipts-{}-{nonce}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|_| ControlError::Storage)?;
        if file.write_all(bytes).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(ControlError::Storage);
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if matches!(fail, Some(WriteFailure::FileSync)) {
            let _ = fs::remove_file(&temp);
            return Err(ControlError::Storage);
        }
        if file.sync_all().is_err() {
            let _ = fs::remove_file(&temp);
            return Err(ControlError::Storage);
        }
        drop(file);
        #[cfg(any(test, feature = "test-hooks"))]
        if matches!(fail, Some(WriteFailure::Rename)) {
            let _ = fs::remove_file(&temp);
            return Err(ControlError::Storage);
        }
        if fs::rename(&temp, self.directory.join("receipts.v1.json")).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(ControlError::Storage);
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if matches!(fail, Some(WriteFailure::DirSync)) {
            return Err(ControlError::Storage);
        }
        sync_directory(&self.directory)
    }

    #[cfg(not(unix))]
    fn write(
        &self,
        _bytes: &[u8],
        #[cfg(any(test, feature = "test-hooks"))] _fail: Option<WriteFailure>,
    ) -> Result<(), ControlError> {
        Err(ControlError::Storage)
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), ControlError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| ControlError::Storage)
}

#[cfg(test)]
mod tests;
