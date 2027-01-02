//! Experimental, host-issued scoped grants for extension clients.
//!
//! This module is not enabled by the server binary. A trusted host installs a
//! registry on `Server` and issues grants from the same process; no HTTP route
//! can mint or revoke them. Grants are deliberately in memory: restart
//! invalidates all authority and a host must use a new generation. Receipts
//! can optionally be backed by a host-selected private durable ledger.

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

fn correlation_bytes(correlation: &OperationCorrelation) -> usize {
    correlation.session.as_ref().map_or(0, String::len)
        + correlation.run.as_ref().map_or(0, String::len)
}

fn receipt_base_bytes(
    operation_id: &str,
    digest: &[u8; 32],
    correlation: &OperationCorrelation,
) -> usize {
    operation_id.len() + digest.len() + correlation_bytes(correlation) + 96
}

fn finished_receipt_bytes(
    operation_id: &str,
    digest: &[u8; 32],
    correlation: &OperationCorrelation,
    status: u16,
    body: usize,
) -> usize {
    receipt_base_bytes(operation_id, digest, correlation)
        .saturating_add(body)
        .saturating_add(if status == 202 && correlation.run.is_none() {
            RECEIPT_CORRELATION_RESERVE.saturating_sub(correlation_bytes(correlation))
        } else {
            0
        })
}

fn receipt_bytes_for(
    operation_id: &str,
    digest: &[u8; 32],
    correlation: &OperationCorrelation,
    state: &ReceiptState,
) -> usize {
    let base = receipt_base_bytes(operation_id, digest, correlation);
    match state {
        ReceiptState::Pending => base
            .saturating_add(
                RECEIPT_CORRELATION_RESERVE.saturating_sub(correlation_bytes(correlation)),
            )
            .saturating_add(RECEIPT_RESPONSE_RESERVE),
        ReceiptState::Finished { status, body } => {
            finished_receipt_bytes(operation_id, digest, correlation, *status, body.len())
        }
        ReceiptState::Interrupted | ReceiptState::Reconciled { .. } => base,
    }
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

fn receipt_inspection(state: &ReceiptState) -> ReceiptInspection {
    match state {
        ReceiptState::Pending => ReceiptInspection::Pending,
        ReceiptState::Finished { status, .. } => ReceiptInspection::Finished { status: *status },
        ReceiptState::Interrupted => ReceiptInspection::Interrupted,
        ReceiptState::Reconciled { outcome } => ReceiptInspection::Reconciled { outcome: *outcome },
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

impl ExtensionControl {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                grants: HashMap::new(),
                floors: HashMap::new(),
                scopes: HashMap::new(),
                now_ms: 0,
                clock_high_water_ms: 0,
                store: None,
                degraded: false,
                #[cfg(any(test, feature = "test-hooks"))]
                fail_write: None,
                #[cfg(any(test, feature = "test-hooks"))]
                write_attempts: 0,
                #[cfg(any(test, feature = "test-hooks"))]
                fail_write_at: None,
            }),
        }
    }

    /// Open a host-selected private ledger directory. This is the only
    /// durable-mode constructor and has no CLI or HTTP activation path.
    pub fn open(directory: impl Into<PathBuf>) -> Result<Self, ControlError> {
        let (inner, store) = open_ledger(&directory.into())?;
        Ok(Self {
            inner: Mutex::new(Inner {
                store: Some(store),
                ..inner
            }),
        })
    }

    /// Test-only durable failure injection used by server integration tests.
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn fail_write_after_commits(&self, additional: usize, stage: u8) {
        let mut inner = self.inner.lock().expect("control lockable");
        let failure = match stage {
            0 => WriteFailure::Temp,
            1 => WriteFailure::FileSync,
            2 => WriteFailure::Rename,
            _ => WriteFailure::DirSync,
        };
        inner.fail_write_at = Some((inner.write_attempts.saturating_add(additional), failure));
    }

    /// Logical time used by the installed server adapter. Memory mode permits
    /// the explicit host-controlled clock; durable mode commits a monotonic
    /// high-water mark and rejects backward moves.
    pub fn set_now(&self, now_ms: u64) -> Result<(), ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        if inner.store.is_none() {
            inner.now_ms = now_ms;
            inner.clock_high_water_ms = inner.clock_high_water_ms.max(now_ms);
            return Ok(());
        }
        inner.ensure_available()?;
        let current = inner.now_ms.max(inner.clock_high_water_ms);
        if now_ms < current {
            return Err(ControlError::Conflict);
        }
        let old_now = inner.now_ms;
        let old_high = inner.clock_high_water_ms;
        inner.now_ms = now_ms;
        inner.clock_high_water_ms = now_ms;
        if let Err(error) = inner.commit() {
            inner.now_ms = old_now;
            inner.clock_high_water_ms = old_high;
            return Err(error);
        }
        Ok(())
    }

    #[must_use]
    pub fn now_ms(&self) -> u64 {
        self.inner.lock().expect("control lockable").now_ms
    }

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

    /// Return metadata only when token, installation and clock are valid.
    pub fn discover(&self, token: &str, installation: &str) -> Result<GrantView, ControlError> {
        let inner = self.inner.lock().expect("control lockable");
        inner.ensure_available()?;
        let now_ms = inner.now_ms;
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

    fn insert_session(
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
    fn begin_operation_correlated_for(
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

    fn delivery_target(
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

    fn correlate_operation(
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

    fn finish_operation(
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

    fn interrupt_operation(&self, token: &str, operation_id: &str) {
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

#[cfg(unix)]
fn token_entropy() -> std::io::Result<[u8; 16]> {
    use std::io::Read;

    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
use nxa_windows::random::random_128 as token_entropy;

fn random_token() -> Result<String, ControlError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    for chunk in bytes.chunks_mut(16) {
        let part = token_entropy().map_err(|_| ControlError::Unauthorized)?;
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
        || spec.max_runs > MAX_GRANT_RUNS
        || spec.expires_ms == 0
        || spec.generation == 0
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
    let floor = inner
        .floors
        .get(&(
            grant.spec.principal.clone(),
            grant.spec.installation.clone(),
        ))
        .copied()
        .unwrap_or(0);
    if grant.spec.generation < floor {
        return Err(ControlError::Unauthorized);
    }
    if !inner.scopes.contains_key(&grant.scope()) {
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

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> Result<(), ControlError> {
    Err(ControlError::Storage)
}

fn exact_path_equal(left: &Path, right: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        left.as_os_str().as_bytes() == right.as_os_str().as_bytes()
    }
    #[cfg(not(unix))]
    {
        left.as_os_str() == right.as_os_str()
    }
}

fn correlation_json(correlation: &OperationCorrelation) -> Value {
    let mut value = Map::new();
    if let Some(session) = &correlation.session {
        value.insert("session".to_owned(), json!(session));
    }
    if let Some(run) = &correlation.run {
        value.insert("run".to_owned(), json!(run));
    }
    Value::Object(value)
}

fn open_ledger(directory: &Path) -> Result<(Inner, LedgerStore), ControlError> {
    let metadata = fs::symlink_metadata(directory).map_err(|_| ControlError::Storage)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ControlError::Storage);
    }
    let canonical = fs::canonicalize(directory).map_err(|_| ControlError::Storage)?;
    if !exact_path_equal(&canonical, directory) {
        return Err(ControlError::Storage);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o7777 != 0o700 {
            return Err(ControlError::Storage);
        }
    }
    #[cfg(not(unix))]
    {
        return Err(ControlError::Storage);
    }
    let lock_path = directory.join("control.lock");
    let mut lock_options = OpenOptions::new();
    lock_options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600);
    }
    let lock = lock_options
        .open(&lock_path)
        .map_err(|_| ControlError::Storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let lock_owner = lock.metadata().map_err(|_| ControlError::Storage)?;
        if lock_owner.uid() != metadata.uid() {
            drop(lock);
            let _ = fs::remove_file(&lock_path);
            return Err(ControlError::Storage);
        }
    }
    let store = LedgerStore {
        directory: directory.to_path_buf(),
        lock_path,
        _lock: lock,
    };
    let ledger_path = directory.join("receipts.v1.json");
    match fs::symlink_metadata(&ledger_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.len() > MAX_LEDGER_BYTES as u64
            {
                return Err(ControlError::Storage);
            }
            let mut text = String::new();
            File::open(&ledger_path)
                .and_then(|mut file| file.read_to_string(&mut text))
                .map_err(|_| ControlError::Storage)?;
            let value = nxa_validation::parse_document_object(&text, MAX_LEDGER_BYTES)
                .map_err(|_| ControlError::Storage)?;
            let inner = parse_ledger(&value, true)?;
            Ok((inner, store))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((
            Inner {
                grants: HashMap::new(),
                floors: HashMap::new(),
                scopes: HashMap::new(),
                now_ms: 0,
                clock_high_water_ms: 0,
                store: None,
                degraded: false,
                #[cfg(any(test, feature = "test-hooks"))]
                fail_write: None,
                #[cfg(any(test, feature = "test-hooks"))]
                write_attempts: 0,
                #[cfg(any(test, feature = "test-hooks"))]
                fail_write_at: None,
            },
            store,
        )),
        Err(_) => Err(ControlError::Storage),
    }
}

fn closed_object<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, ControlError> {
    let object = value.as_object().ok_or(ControlError::Storage)?;
    if object.len() != allowed.len() || !object.keys().all(|key| allowed.contains(&key.as_str())) {
        return Err(ControlError::Storage);
    }
    Ok(object)
}

fn required_string(object: &Map<String, Value>, key: &str) -> Result<String, ControlError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(ControlError::Storage)
}

fn required_u64(object: &Map<String, Value>, key: &str) -> Result<u64, ControlError> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(ControlError::Storage)
}

fn required_u32(object: &Map<String, Value>, key: &str) -> Result<u32, ControlError> {
    u32::try_from(required_u64(object, key)?).map_err(|_| ControlError::Storage)
}

fn optional_string(object: &Map<String, Value>, key: &str) -> Result<Option<String>, ControlError> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(ControlError::Storage),
    }
}

fn parse_ledger(value: &Value, reopened: bool) -> Result<Inner, ControlError> {
    let document = closed_object(
        value,
        &["version", "clock_high_water_ms", "floors", "scopes"],
    )?;
    if required_u64(document, "version")? != 1 {
        return Err(ControlError::Storage);
    }
    let high_water = required_u64(document, "clock_high_water_ms")?;
    let mut floors = HashMap::new();
    let floor_values = document
        .get("floors")
        .and_then(Value::as_array)
        .ok_or(ControlError::Storage)?;
    if floor_values.len() > MAX_FLOORS {
        return Err(ControlError::Storage);
    }
    for floor in floor_values {
        let floor = closed_object(floor, &["principal", "installation", "generation"])?;
        let principal = required_string(floor, "principal")?;
        let installation = required_string(floor, "installation")?;
        let generation = required_u64(floor, "generation")?;
        if !valid_id(&principal)
            || !valid_installation(&installation)
            || generation == 0
            || floors
                .insert((principal, installation), generation)
                .is_some()
        {
            return Err(ControlError::Storage);
        }
    }
    let mut scopes = HashMap::new();
    let scope_values = document
        .get("scopes")
        .and_then(Value::as_array)
        .ok_or(ControlError::Storage)?;
    if scope_values.len() > MAX_SCOPES {
        return Err(ControlError::Storage);
    }
    let mut receipt_total = 0usize;
    for scope in scope_values {
        let object = closed_object(
            scope,
            &[
                "principal",
                "installation",
                "generation",
                "project",
                "models",
                "allowed_operations",
                "max_sessions",
                "max_runs",
                "expires_ms",
                "expired_operations",
                "receipts",
            ],
        )?;
        let principal = required_string(object, "principal")?;
        let installation = required_string(object, "installation")?;
        let generation = required_u64(object, "generation")?;
        let project = required_string(object, "project")?;
        let models = required_string_array(object, "models")?;
        let operation_names = required_string_array(object, "allowed_operations")?;
        let mut operations = BTreeSet::new();
        for name in &operation_names {
            let operation = Operation::parse(name).ok_or(ControlError::Storage)?;
            if !operations.insert(operation) {
                return Err(ControlError::Storage);
            }
        }
        let spec = GrantSpec {
            principal,
            installation,
            generation,
            project,
            models,
            operations,
            max_sessions: required_u32(object, "max_sessions")?,
            max_runs: required_u32(object, "max_runs")?,
            expires_ms: required_u64(object, "expires_ms")?,
        };
        validate_spec(&spec).map_err(|_| ControlError::Storage)?;
        let key = OperationScope::from_spec(&spec);
        if scopes.contains_key(&key) {
            return Err(ControlError::Storage);
        }
        let floor = floors
            .get(&(spec.principal.clone(), spec.installation.clone()))
            .copied()
            .ok_or(ControlError::Storage)?;
        if floor < spec.generation {
            return Err(ControlError::Storage);
        }
        let filter_value = required_string(object, "expired_operations")?;
        let expired_operations = ExpiredOperations::from_hex(&filter_value)?;
        let receipt_values = object
            .get("receipts")
            .and_then(Value::as_array)
            .ok_or(ControlError::Storage)?;
        if receipt_values.len() > MAX_RECEIPTS {
            return Err(ControlError::Storage);
        }
        let mut receipts = Vec::with_capacity(receipt_values.len());
        for receipt in receipt_values {
            let object = receipt.as_object().ok_or(ControlError::Storage)?;
            for key in object.keys() {
                let allowed = matches!(
                    key.as_str(),
                    "id" | "digest"
                        | "created_ms"
                        | "resolved_ms"
                        | "state"
                        | "status"
                        | "reconcile_outcome"
                        | "correlation"
                );
                if !allowed {
                    return Err(ControlError::Storage);
                }
            }
            let operation_id = required_string(object, "id")?;
            if !valid_id(&operation_id) {
                return Err(ControlError::Storage);
            }
            let digest = hex_decode(&required_string(object, "digest")?, 32)?;
            let mut digest_array = [0u8; 32];
            digest_array.copy_from_slice(&digest);
            let created_ms = required_u64(object, "created_ms")?;
            let resolved_ms = match object.get("resolved_ms") {
                None => None,
                Some(value) => Some(value.as_u64().ok_or(ControlError::Storage)?),
            };
            if created_ms > high_water || resolved_ms.is_some_and(|resolved| resolved > high_water)
            {
                return Err(ControlError::Storage);
            }
            let state_name = required_string(object, "state")?;
            let correlation =
                parse_correlation(object.get("correlation").ok_or(ControlError::Storage)?)?;
            let state = match state_name.as_str() {
                "pending" => {
                    if object.contains_key("status") || object.contains_key("reconcile_outcome") {
                        return Err(ControlError::Storage);
                    }
                    if reopened {
                        ReceiptState::Interrupted
                    } else {
                        ReceiptState::Pending
                    }
                }
                "finished" => {
                    if object.contains_key("reconcile_outcome") || resolved_ms.is_none() {
                        return Err(ControlError::Storage);
                    }
                    let status = u16::try_from(required_u64(object, "status")?)
                        .map_err(|_| ControlError::Storage)?;
                    ReceiptState::Finished {
                        status,
                        body: Vec::new(),
                    }
                }
                "interrupted" => {
                    if object.contains_key("status") || object.contains_key("reconcile_outcome") {
                        return Err(ControlError::Storage);
                    }
                    ReceiptState::Interrupted
                }
                "reconciled" => {
                    if object.contains_key("status") || resolved_ms.is_none() {
                        return Err(ControlError::Storage);
                    }
                    let outcome =
                        ReconcileOutcome::parse(&required_string(object, "reconcile_outcome")?)
                            .ok_or(ControlError::Storage)?;
                    ReceiptState::Reconciled { outcome }
                }
                _ => return Err(ControlError::Storage),
            };
            if matches!(state, ReceiptState::Pending | ReceiptState::Interrupted)
                && resolved_ms.is_some()
            {
                return Err(ControlError::Storage);
            }
            if receipts
                .iter()
                .any(|existing: &Receipt| existing.operation_id == operation_id)
            {
                return Err(ControlError::Storage);
            }
            receipts.push(Receipt {
                live_target: None,
                live_operation: None,
                operation_id,
                digest: digest_array,
                created_ms,
                resolved_ms: if reopened && state_name == "pending" {
                    None
                } else {
                    resolved_ms
                },
                state,
                correlation,
            });
        }
        let record = ScopeLedger {
            spec,
            receipts,
            expired_operations,
            recent_expirations: Default::default(),
        };
        if record.receipt_bytes() > MAX_RECEIPT_BYTES {
            return Err(ControlError::Storage);
        }
        receipt_total = receipt_total
            .checked_add(record.receipt_bytes())
            .ok_or(ControlError::Storage)?;
        if receipt_total > MAX_LEDGER_BYTES {
            return Err(ControlError::Storage);
        }
        scopes.insert(key, record);
    }
    Ok(Inner {
        grants: HashMap::new(),
        floors,
        scopes,
        now_ms: high_water,
        clock_high_water_ms: high_water,
        store: None,
        degraded: false,
        #[cfg(any(test, feature = "test-hooks"))]
        fail_write: None,
        #[cfg(any(test, feature = "test-hooks"))]
        write_attempts: 0,
        #[cfg(any(test, feature = "test-hooks"))]
        fail_write_at: None,
    })
}

fn required_string_array(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, ControlError> {
    let values = object
        .get(key)
        .and_then(Value::as_array)
        .ok_or(ControlError::Storage)?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(ControlError::Storage)
        })
        .collect()
}

fn parse_correlation(value: &Value) -> Result<OperationCorrelation, ControlError> {
    let object = value.as_object().ok_or(ControlError::Storage)?;
    if !object
        .keys()
        .all(|key| matches!(key.as_str(), "session" | "run"))
    {
        return Err(ControlError::Storage);
    }
    let correlation = OperationCorrelation {
        session: optional_string(object, "session")?,
        run: optional_string(object, "run")?,
    };
    validate_correlation(&correlation).map_err(|_| ControlError::Storage)?;
    Ok(correlation)
}

fn valid_installation(installation: &str) -> bool {
    installation.len() == 64 && installation.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_correlation(correlation: &OperationCorrelation) -> Result<(), ControlError> {
    if correlation
        .session
        .as_deref()
        .is_some_and(|id| !valid_id(id))
        || correlation.run.as_deref().is_some_and(|id| !valid_id(id))
    {
        return Err(ControlError::Invalid);
    }
    Ok(())
}

fn merge_correlation(
    existing: &mut OperationCorrelation,
    update: &OperationCorrelation,
) -> Result<(), ControlError> {
    if update.session.as_ref().is_some_and(|session| {
        existing
            .session
            .as_ref()
            .is_some_and(|current| current != session)
    }) || update
        .run
        .as_ref()
        .is_some_and(|run| existing.run.as_ref().is_some_and(|current| current != run))
    {
        return Err(ControlError::Conflict);
    }
    if let Some(session) = &update.session {
        existing.session = Some(session.clone());
    }
    if let Some(run) = &update.run {
        existing.run = Some(run.clone());
    }
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn hex_decode(value: &str, length: usize) -> Result<Vec<u8>, ControlError> {
    if value.len() != length * 2
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ControlError::Storage);
    }
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(length);
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char)
            .to_digit(16)
            .ok_or(ControlError::Storage)?;
        let low = (pair[1] as char)
            .to_digit(16)
            .ok_or(ControlError::Storage)?;
        decoded.push(((high << 4) | low) as u8);
    }
    Ok(decoded)
}

fn push_lp(target: &mut Vec<u8>, bytes: &[u8]) -> Result<(), ControlError> {
    let length = u32::try_from(bytes.len()).map_err(|_| ControlError::Invalid)?;
    target.extend_from_slice(&length.to_be_bytes());
    target.extend_from_slice(bytes);
    if target.len() > MAX_NORMALIZED_BYTES {
        return Err(ControlError::Invalid);
    }
    Ok(())
}

/// Build the exact canonical byte stream specified in contract 07 section 7.
/// `begin_operation` hashes these bytes with SHA-256.
pub fn normalized_request(
    operation: Operation,
    targets: &[&str],
    fields: &[(&str, &str)],
) -> Result<Vec<u8>, ControlError> {
    let (expected_targets, expected_fields): (usize, &[&str]) = match operation {
        Operation::SessionCreate => (0, &["provider", "model"]),
        Operation::RunSubmit => (1, &["input", "profile"]),
        Operation::RunCancel => (2, &[]),
        Operation::QueueAdd => (1, &["input", "profile", "submission_id"]),
        Operation::RunSteer => (2, &["input", "profile", "submission_id"]),
        Operation::SessionRestore => (1, &["provider", "model"]),
        Operation::HistoryRewind => (1, &["target", "revision", "head"]),
        Operation::SessionClose => (1, &[]),
        Operation::SessionList | Operation::SessionInspect | Operation::SessionHistory => {
            return Err(ControlError::Invalid);
        }
        Operation::RunSnapshot
        | Operation::RunObserve
        | Operation::RunLifecycle
        | Operation::ReceiptRead => {
            return Err(ControlError::Invalid);
        }
    };
    if targets.len() != expected_targets
        || fields.len() != expected_fields.len()
        || targets.iter().any(|target| !valid_id(target))
        || fields
            .iter()
            .zip(expected_fields.iter())
            .any(|((name, _), expected)| name != expected)
    {
        return Err(ControlError::Invalid);
    }
    let mut bytes = Vec::new();
    push_lp(&mut bytes, b"NXA-EXT-OPERATION/1")?;
    push_lp(&mut bytes, operation.as_str().as_bytes())?;
    bytes.extend_from_slice(
        &u32::try_from(targets.len())
            .map_err(|_| ControlError::Invalid)?
            .to_be_bytes(),
    );
    for target in targets {
        push_lp(&mut bytes, target.as_bytes())?;
    }
    bytes.extend_from_slice(
        &u32::try_from(fields.len())
            .map_err(|_| ControlError::Invalid)?
            .to_be_bytes(),
    );
    for (name, value) in fields {
        push_lp(&mut bytes, name.as_bytes())?;
        push_lp(&mut bytes, value.as_bytes())?;
    }
    Ok(bytes)
}

/// Digest of one canonical typed request; exported for conformance fixtures.
pub fn operation_digest(
    operation: Operation,
    targets: &[&str],
    fields: &[(&str, &str)],
) -> Result<[u8; 32], ControlError> {
    Ok(sha256(&normalized_request(operation, targets, fields)?))
}

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_length = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_length.to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            words[index] = u32::from_be_bytes(*chunk);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
    let mut digest = [0u8; 32];
    for (chunk, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    digest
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
    fn connection_owner_is_not_a_bearer_and_disconnect_withdraws_pending_work() {
        let control = Arc::new(ExtensionControl::new());
        let owner = control.issue_connection(spec(0)).unwrap();
        let mut other = spec(0);
        other.principal = "reviewer".into();
        let sibling = control.issue_connection(other).unwrap();
        assert_ne!(owner.connection(), sibling.connection());
        assert_eq!(
            control.discover(owner.connection(), &installation()),
            Err(ControlError::Unauthorized)
        );
        let transport = owner.transport_token().to_owned();
        assert!(control.discover(&transport, &installation()).is_ok());
        let lease = owner
            .lease_session(Operation::SessionCreate, "same")
            .unwrap();
        let sibling_lease = sibling
            .lease_session(Operation::SessionCreate, "same")
            .unwrap();
        let work = owner
            .authorize_session(Operation::RunSubmit, "same")
            .unwrap();
        let mut reservation = control.reserve_run(&work).unwrap();
        owner.check_session(&work).unwrap();
        assert_eq!(sibling.check_session(&work), Err(ControlError::Forbidden));
        drop(owner);
        assert_eq!(
            control.discover(&transport, &installation()),
            Err(ControlError::Unauthorized)
        );
        assert!(!lease.owns("same", None));
        assert!(sibling_lease.owns("same", None));
        assert_eq!(reservation.admit(), Err(ControlError::Unauthorized));
        assert_eq!(work.recheck(), Err(ControlError::Unauthorized));
        let mut next = spec(0);
        next.generation = 2;
        let replacement = control.issue_connection(next).unwrap();
        assert_eq!(replacement.discover().unwrap().generation, 2);
        assert!(
            replacement
                .authorize_session(Operation::RunSubmit, "same")
                .is_err()
        );
        assert_eq!(
            replacement.check_session(&work),
            Err(ControlError::Forbidden)
        );
    }

    #[test]
    fn queued_receipt_gains_one_eventual_run_and_rejects_other_operations() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(1_000).unwrap();
        let mut grant = spec(1_000);
        grant.operations.insert(Operation::QueueAdd);
        grant.expires_ms = 50_000;
        let owner = control.issue_connection(grant).unwrap();
        let _lease = owner
            .lease_session(Operation::SessionCreate, "session")
            .unwrap();
        let target = owner
            .authorize_session(Operation::QueueAdd, "session")
            .unwrap();
        let OperationReceipt::Reserved(ticket) = owner
            .begin_operation(&target, "queued", b"input", None)
            .unwrap()
        else {
            panic!("fresh queue operation");
        };
        ticket.finish(Some((202, b"{}".to_vec()))).unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        control
            .correlate_queued_run(&scope, "queued", "run-1")
            .unwrap();
        let inspected = control.inspect_operation(&scope, "queued").unwrap();
        assert_eq!(inspected.correlation.run.as_deref(), Some("run-1"));
        control
            .correlate_queued_run(&scope, "queued", "run-1")
            .unwrap();
        assert_eq!(
            control.correlate_queued_run(&scope, "queued", "run-2"),
            Err(ControlError::Conflict)
        );

        let submit = owner
            .authorize_session(Operation::RunSubmit, "session")
            .unwrap();
        let OperationReceipt::Reserved(ticket) = owner
            .begin_operation(&submit, "submitted", b"input", None)
            .unwrap()
        else {
            panic!("fresh submit operation");
        };
        ticket.finish(Some((201, b"{}".to_vec()))).unwrap();
        assert_eq!(
            control.correlate_queued_run(&scope, "submitted", "run-3"),
            Err(ControlError::Conflict)
        );
        let OperationReceipt::Reserved(ticket) = owner
            .begin_operation(&target, "queued-after-revoke", b"input", None)
            .unwrap()
        else {
            panic!("fresh second queue operation");
        };
        ticket.finish(Some((202, b"{}".to_vec()))).unwrap();
        assert!(control.revoke(&owner.token));
        control
            .correlate_queued_run(&scope, "queued-after-revoke", "run-late")
            .unwrap();
        let inspected = control
            .inspect_operation(&scope, "queued-after-revoke")
            .unwrap();
        assert_eq!(inspected.correlation.run.as_deref(), Some("run-late"));
        control
            .correlate_queued_run(&scope, "queued", "run-1")
            .unwrap();
    }

    #[test]
    fn connection_receipt_requires_finished_operation_and_original_instance() {
        let control = Arc::new(ExtensionControl::new());
        let owner = control.issue_connection(spec(0)).unwrap();
        let lease = owner
            .lease_session(Operation::SessionCreate, "session")
            .unwrap();
        let target = owner
            .authorize_session(Operation::RunSubmit, "session")
            .unwrap();
        let OperationReceipt::Reserved(ticket) = owner
            .begin_operation(&target, "submit", b"input", None)
            .unwrap()
        else {
            panic!("fresh operation");
        };
        assert_eq!(
            owner.check_delivery(&target, "submit"),
            Err(ControlError::Forbidden)
        );
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        owner.check_delivery(&target, "submit").unwrap();
        let cancel = owner
            .authorize_session(Operation::RunCancel, "session")
            .unwrap();
        assert_eq!(
            owner.check_delivery(&cancel, "submit"),
            Err(ControlError::Forbidden)
        );
        drop(lease);
        let _next = owner
            .lease_session(Operation::SessionCreate, "session")
            .unwrap();
        let rebound = owner
            .authorize_session(Operation::RunSubmit, "session")
            .unwrap();
        assert!(matches!(
            owner.begin_operation(&rebound, "submit", b"input", None),
            Err(ControlError::Forbidden)
        ));
    }

    #[test]
    fn grants_bind_installation_generation_expiry_and_revocation() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(10).unwrap();
        let token = control.issue(spec(10)).unwrap();
        assert!(matches!(
            control.discover(&token, &"b".repeat(64)),
            Err(ControlError::Unauthorized)
        ));
        control.set_now(110).unwrap();
        assert!(matches!(
            control.discover(&token, &installation()),
            Err(ControlError::Expired)
        ));
        control.set_now(109).unwrap();
        assert_eq!(
            control
                .discover(&token, &installation())
                .unwrap()
                .generation,
            1
        );
        assert!(
            control
                .issue(GrantSpec {
                    generation: 2,
                    ..spec(109)
                })
                .is_ok()
        );
        assert!(matches!(
            control.issue(spec(109)),
            Err(ControlError::Conflict)
        ));
        assert!(control.revoke(&token));
        control.set_now(10).unwrap();
        assert!(matches!(
            control.issue(spec(10)),
            Err(ControlError::Conflict)
        ));
        assert!(matches!(
            control.discover(&token, &installation()),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            control.authorize(&token, &installation(), Operation::RunSubmit),
            Err(ControlError::Unauthorized)
        ));
    }

    #[test]
    fn a_new_activation_cannot_accept_an_old_token_or_issue_expired_scope() {
        let old = Arc::new(ExtensionControl::new());
        let token = old.issue(spec(0)).unwrap();
        let new = Arc::new(ExtensionControl::new());
        new.set_now(0).unwrap();
        assert!(matches!(
            new.discover(&token, &installation()),
            Err(ControlError::Unauthorized)
        ));
        new.set_now(100).unwrap();
        assert!(matches!(new.issue(spec(0)), Err(ControlError::Expired)));
    }

    #[test]
    fn the_closed_matrix_rejects_absent_operations_and_expired_scopes() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSnapshot]),
                ..spec(0)
            })
            .unwrap();
        assert!(
            control
                .authorize(&token, &installation(), Operation::RunSnapshot)
                .is_ok()
        );
        assert!(matches!(
            control.authorize(&token, &installation(), Operation::RunCancel),
            Err(ControlError::Forbidden)
        ));
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"body",
            ),
            Err(ControlError::Forbidden)
        ));
        control.set_now(100).unwrap();
        assert!(matches!(
            control.authorize(&token, &installation(), Operation::RunSnapshot),
            Err(ControlError::Expired)
        ));
        assert_eq!(Operation::parse("run.observe"), Some(Operation::RunObserve));
        assert_eq!(Operation::parse("queue.add"), Some(Operation::QueueAdd));
        assert_eq!(Operation::parse("run.steer"), Some(Operation::RunSteer));
        assert_eq!(
            Operation::parse("session.restore"),
            Some(Operation::SessionRestore)
        );
        assert!(Operation::parse("approval.decide").is_none());
        assert!(Operation::parse("run.*").is_none());
    }

    #[test]
    fn session_ownership_is_separate_from_identity_and_quota_is_reserved() {
        let control = Arc::new(ExtensionControl::new());
        let first = control.issue(spec(0)).unwrap();
        let second = control
            .issue(GrantSpec {
                principal: "planner-two".into(),
                ..spec(0)
            })
            .unwrap();
        control
            .bind_session(
                &first,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        assert!(matches!(
            control.bind_session(
                &first,
                &installation(),
                Operation::SessionCreate,
                "session-two",
            ),
            Err(ControlError::Limit)
        ));
        assert!(matches!(
            control
                .authorize_session(&first, &installation(), Operation::RunSubmit, "session-two",),
            Err(ControlError::Forbidden)
        ));
        assert!(matches!(
            control.authorize_session(
                &second,
                &installation(),
                Operation::RunSubmit,
                "session-one",
            ),
            Err(ControlError::Forbidden)
        ));
        let scoped = control
            .authorize_session(&first, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let mut one = control.reserve_run(&scoped).unwrap();
        let mut two = control.reserve_run(&scoped).unwrap();
        assert!(matches!(
            control.reserve_run(&scoped),
            Err(ControlError::Limit)
        ));
        one.admit().unwrap();
        two.admit().unwrap();
        assert!(matches!(
            control.reserve_run(&scoped),
            Err(ControlError::Limit)
        ));
        assert_eq!(
            control
                .discover(&first, &installation())
                .unwrap()
                .accepted_runs,
            2
        );
    }

    #[test]
    fn stale_scoped_session_cannot_operate_after_same_id_rebind() {
        let control = Arc::new(ExtensionControl::new());
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([
                    Operation::SessionCreate,
                    Operation::RunSubmit,
                    Operation::ReceiptRead,
                ]),
                ..spec(0)
            })
            .unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation_correlated(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"body",
                OperationCorrelation {
                    session: Some("session-one".into()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("fresh receipt");
        };
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        let delivery =
            || control.check_delivery(&token, &installation(), Operation::RunSubmit, "op-1");
        delivery().unwrap();
        let stale_submit = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let stale_reader = control
            .authorize_session(
                &token,
                &installation(),
                Operation::ReceiptRead,
                "session-one",
            )
            .unwrap();
        control.release_session(&token, "session-one");
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();

        assert_eq!(stale_submit.recheck(), Err(ControlError::Forbidden));
        assert_eq!(delivery(), Err(ControlError::Forbidden));
        assert_eq!(stale_reader.recheck(), Err(ControlError::Forbidden));
        assert_eq!(
            control.reserve_run(&stale_submit).err(),
            Some(ControlError::Unauthorized)
        );
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert_eq!(
            stale_reader.read_receipt(&scope, "op-1").err(),
            Some(ControlError::Forbidden)
        );

        let fresh_submit = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        fresh_submit.recheck().unwrap();
        drop(control.reserve_run(&fresh_submit).unwrap());
        let fresh_reader = control
            .authorize_session(
                &token,
                &installation(),
                Operation::ReceiptRead,
                "session-one",
            )
            .unwrap();
        assert_eq!(
            fresh_reader.read_receipt(&scope, "op-1").unwrap(),
            ReceiptRead {
                state: ReceiptInspection::Finished { status: 201 },
                correlation: Some(OperationCorrelation {
                    session: Some("session-one".into()),
                    run: None,
                }),
            }
        );
    }

    #[test]
    fn stale_run_reservations_cannot_operate_on_a_rebound_session() {
        let control = Arc::new(ExtensionControl::new());
        let token = control
            .issue(GrantSpec {
                max_runs: 4,
                ..spec(0)
            })
            .unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let stale_scoped = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let mut stale_admitted = control.reserve_run(&stale_scoped).unwrap();
        stale_admitted.admit().unwrap();
        let mut stale_pending = control.reserve_run(&stale_scoped).unwrap();
        control.release_session(&token, "session-one");
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let fresh_scoped = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let mut fresh_admitted = control.reserve_run(&fresh_scoped).unwrap();
        fresh_admitted.admit().unwrap();
        let fresh_pending = control.reserve_run(&fresh_scoped).unwrap();
        let inspected = control.inspect(&token).unwrap();
        assert_eq!(inspected.accepted_runs, 2);
        assert_eq!(inspected.reserved_runs, 2);

        assert_eq!(stale_pending.admit(), Err(ControlError::Forbidden));
        assert_eq!(
            control.reserve_run(&fresh_scoped).err(),
            Some(ControlError::Limit)
        );
        assert_eq!(control.inspect(&token).unwrap().accepted_runs, 2);
        stale_admitted.rollback();
        assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
        drop(stale_pending);
        assert_eq!(control.inspect(&token).unwrap().reserved_runs, 1);
        drop(fresh_pending);
        assert_eq!(control.inspect(&token).unwrap().reserved_runs, 0);
        assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
    }

    #[test]
    fn rollback_refunds_only_the_admitted_slot_and_never_steals_reservations() {
        let control = Arc::new(ExtensionControl::new());
        let token = control.issue(spec(0)).unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let scoped = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let mut first = control.reserve_run(&scoped).unwrap();
        let pending = control.reserve_run(&scoped).unwrap();
        first.admit().unwrap();
        first.rollback();
        drop(pending);
        let mut next_one = control.reserve_run(&scoped).unwrap();
        let mut next_two = control.reserve_run(&scoped).unwrap();
        assert!(matches!(
            control.reserve_run(&scoped),
            Err(ControlError::Limit)
        ));
        next_one.admit().unwrap();
        next_one.rollback();
        next_two.admit().unwrap();
        assert_eq!(
            control
                .discover(&token, &installation())
                .unwrap()
                .accepted_runs,
            1
        );
    }

    #[test]
    fn revocation_before_admission_refuses_and_after_admission_is_recorded() {
        let control = Arc::new(ExtensionControl::new());
        let token = control.issue(spec(0)).unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let scoped = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let mut reservation = control.reserve_run(&scoped).unwrap();
        assert!(control.revoke(&token));
        assert!(matches!(
            reservation.admit(),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(scoped.recheck(), Err(ControlError::Unauthorized)));

        let token = control
            .issue(GrantSpec {
                generation: 2,
                ..spec(0)
            })
            .unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-two",
            )
            .unwrap();
        let scoped = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-two")
            .unwrap();
        let mut admitted = control.reserve_run(&scoped).unwrap();
        admitted.admit().unwrap();
        assert_eq!(
            control
                .discover(&token, &installation())
                .unwrap()
                .accepted_runs,
            1
        );
        assert!(control.revoke(&token));
        assert!(matches!(
            control.discover(&token, &installation()),
            Err(ControlError::Unauthorized)
        ));
        admitted.rollback();
        assert!(matches!(
            control.reserve_run(&scoped),
            Err(ControlError::Unauthorized)
        ));
    }

    #[test]
    fn expiry_is_observed_at_recheck_and_admission_without_stale_clock_input() {
        let control = Arc::new(ExtensionControl::new());
        let token = control.issue(spec(0)).unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let scoped = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let mut reservation = control.reserve_run(&scoped).unwrap();
        control.set_now(100).unwrap();
        assert!(matches!(reservation.admit(), Err(ControlError::Expired)));
        assert!(matches!(scoped.recheck(), Err(ControlError::Expired)));
        assert!(matches!(
            control.reserve_run(&scoped),
            Err(ControlError::Expired)
        ));
    }

    #[test]
    fn receipts_replay_exact_requests_conflict_on_change_and_bound_retention() {
        let control = Arc::new(ExtensionControl::new());
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: RECEIPT_TTL_MS * 3,
                ..spec(0)
            })
            .unwrap();
        let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"same",
        ) else {
            panic!("fresh receipt");
        };
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"same",
            ),
            Err(ControlError::Conflict)
        ));
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"changed",
            ),
            Err(ControlError::Conflict)
        ));
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"same",
            ),
            Ok(OperationReceipt::Replay { status: 201, .. })
        ));
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"changed",
            ),
            Err(ControlError::Conflict)
        ));
        control.set_now(RECEIPT_TTL_MS - 1).unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"same",
            ),
            Ok(OperationReceipt::Replay { .. })
        ));
        control.set_now(RECEIPT_TTL_MS).unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"same",
            ),
            Err(ControlError::Expired)
        ));
        for index in 2..=(MAX_RECEIPTS + 1) {
            let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                &format!("op-{index}"),
                b"x",
            ) else {
                panic!("within budget");
            };
            ticket.finish(Some((201, vec![b'a'; 256]))).unwrap();
        }
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-after-limit",
                b"new",
            ),
            Err(ControlError::Limit)
        ));
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"same",
            ),
            Err(ControlError::Expired)
        ));
        control.set_now(RECEIPT_TTL_MS * 2).unwrap();
        assert!(matches!(
            control.begin_operation(&token, &installation(), Operation::RunSubmit, "op-2", b"x",),
            Err(ControlError::Expired)
        ));
        assert_eq!(control.retained_receipt_count(), 0);
        let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-fresh",
            b"fresh",
        ) else {
            panic!("aged tombstones free capacity");
        };
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        assert_eq!(control.retained_receipt_count(), 1);
    }

    #[test]
    fn expired_receipts_do_not_starve_another_principal_and_drop_records_interruption() {
        let control = Arc::new(ExtensionControl::new());
        let first = control
            .issue(GrantSpec {
                principal: "planner-one".into(),
                generation: 1,
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: RECEIPT_TTL_MS * 4,
                ..spec(0)
            })
            .unwrap();
        let second = control
            .issue(GrantSpec {
                principal: "planner-two".into(),
                generation: 1,
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: RECEIPT_TTL_MS * 4,
                ..spec(0)
            })
            .unwrap();
        for index in 1..=MAX_RECEIPTS {
            let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
                &first,
                &installation(),
                Operation::RunSubmit,
                &format!("first-{index}"),
                b"first",
            ) else {
                panic!("within first principal budget");
            };
            ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        }
        assert_eq!(control.retained_receipt_count(), MAX_RECEIPTS);
        control.set_now(RECEIPT_TTL_MS).unwrap();
        assert!(matches!(
            control.begin_operation(
                &first,
                &installation(),
                Operation::RunSubmit,
                "first-1",
                b"first",
            ),
            Err(ControlError::Expired)
        ));
        assert_eq!(control.retained_receipt_count(), 0);
        let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
            &second,
            &installation(),
            Operation::RunSubmit,
            "second-1",
            b"second",
        ) else {
            panic!("another principal keeps its own receipt budget");
        };
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        assert_eq!(control.retained_receipt_count(), 1);

        let Ok(OperationReceipt::Reserved(dropped)) = control.begin_operation(
            &first,
            &installation(),
            Operation::RunSubmit,
            "dropped-1",
            b"dropped",
        ) else {
            panic!("fresh interrupted receipt");
        };
        drop(dropped);
        assert_eq!(control.retained_receipt_count(), 2);
        let inspected = control.inspect(&first).unwrap();
        assert!(
            inspected
                .accepted_operations
                .contains(&("dropped-1".to_owned(), ReceiptInspection::Interrupted,))
        );
        assert!(matches!(
            control.begin_operation(
                &first,
                &installation(),
                Operation::RunSubmit,
                "dropped-1",
                b"dropped",
            ),
            Err(ControlError::Conflict)
        ));
        let scope = OperationScope {
            principal: "planner-one".into(),
            installation: installation(),
            generation: 1,
        };
        control.set_now(RECEIPT_TTL_MS * 2).unwrap();
        assert!(matches!(
            control.begin_operation(
                &first,
                &installation(),
                Operation::RunSubmit,
                "dropped-1",
                b"dropped",
            ),
            Err(ControlError::Conflict)
        ));
        let inspected = control.inspect_scope(&scope).unwrap();
        assert!(inspected.operations.iter().any(|operation| {
            operation.operation_id == "dropped-1"
                && operation.state == ReceiptInspection::Interrupted
        }));
        control
            .reconcile_operation(
                &scope,
                "dropped-1",
                ReconcileOutcome::Unknown,
                OperationCorrelation::default(),
            )
            .unwrap();
        assert_eq!(
            control.retained_receipt_count(),
            1,
            "reconciliation does not free the slot before its resolution TTL"
        );
        control.set_now(RECEIPT_TTL_MS * 3).unwrap();
        assert!(matches!(
            control.begin_operation(
                &first,
                &installation(),
                Operation::RunSubmit,
                "dropped-1",
                b"dropped",
            ),
            Err(ControlError::Expired)
        ));
        assert_eq!(control.retained_receipt_count(), 0);
    }

    #[test]
    fn revocation_retains_host_inspection_for_an_admitted_in_flight_request() {
        let control = Arc::new(ExtensionControl::new());
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::SessionCreate, Operation::RunSubmit]),
                expires_ms: 1_000,
                ..spec(0)
            })
            .unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let scoped = control
            .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "submit-1",
            b"body",
        ) else {
            panic!("pending receipt");
        };
        let mut reservation = control.reserve_run(&scoped).unwrap();
        reservation.admit().unwrap();
        assert!(control.revoke(&token));
        let inspected = control.inspect(&token).unwrap();
        assert!(inspected.revoked);
        assert_eq!(inspected.accepted_runs, 1);
        assert_eq!(
            inspected.accepted_operations,
            vec![("submit-1".to_owned(), ReceiptInspection::Pending)]
        );
        assert!(matches!(
            control.discover(&token, &installation()),
            Err(ControlError::Unauthorized)
        ));
        ticket.finish(Some((201, b"accepted".to_vec()))).unwrap();
        let inspected = control.inspect(&token).unwrap();
        assert_eq!(
            inspected.accepted_operations,
            vec![(
                "submit-1".to_owned(),
                ReceiptInspection::Finished { status: 201 }
            )]
        );
        assert!(!control.revoke(&token));
    }

    #[test]
    fn receipt_replay_requires_live_scope_and_exact_installation_and_ids() {
        let control = Arc::new(ExtensionControl::new());
        let token = control.issue(spec(0)).unwrap();
        let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"body",
        ) else {
            panic!("fresh receipt");
        };
        assert!(matches!(
            control.begin_operation(
                &token,
                &"b".repeat(64),
                Operation::RunSubmit,
                "op-1",
                b"body",
            ),
            Err(ControlError::Unauthorized)
        ));
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "bad id",
                b"body",
            ),
            Err(ControlError::Invalid)
        ));
        assert!(matches!(
            control.begin_operation(&token, &installation(), Operation::RunSubmit, "op-2", b"",),
            Err(ControlError::Invalid)
        ));
        assert!(control.revoke(&token));
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"body",
            ),
            Err(ControlError::Unauthorized)
        ));
    }

    #[test]
    fn normalized_digest_and_sha256_match_pinned_vectors() {
        assert_eq!(
            hex_encode(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let create = normalized_request(
            Operation::SessionCreate,
            &[],
            &[("provider", "mock"), ("model", "m")],
        )
        .unwrap();
        assert_eq!(
            hex_encode(&create),
            "000000134e58412d4558542d4f5045524154494f4e2f310000000e73657373696f6e2e63726561746500000000000000020000000870726f7669646572000000046d6f636b000000056d6f64656c000000016d"
        );
        assert_eq!(
            hex_encode(
                &operation_digest(
                    Operation::SessionCreate,
                    &[],
                    &[("provider", "mock"), ("model", "m")]
                )
                .unwrap()
            ),
            "fca2f1f6835fe41731a7764b8da70bc9620b08023302971067fe0e45d0242949"
        );
        assert_eq!(
            hex_encode(
                &operation_digest(
                    Operation::RunSubmit,
                    &["session-one"],
                    &[("input", "hello"), ("profile", "extension")]
                )
                .unwrap()
            ),
            "ad5036abee98f8e8dc828756aa327fdd1baf8acdc3eba20e9354e3772ff11ef4"
        );
        assert_eq!(
            hex_encode(
                &operation_digest(
                    Operation::RunSubmit,
                    &["session-one"],
                    &[("input", "中"), ("profile", "extension")]
                )
                .unwrap()
            ),
            "cfb7a37e5a81e83f6ed52653ccc136a42a2232fd34ed9b58402681e91483cdae"
        );
        assert!(
            normalized_request(
                Operation::RunSubmit,
                &["sess%2F"],
                &[("input", "x"), ("profile", "p")]
            )
            .is_err()
        );
        assert_eq!(
            hex_encode(
                &operation_digest(Operation::RunCancel, &["session-one", "run-1"], &[]).unwrap()
            ),
            "1354191eeeb463819e129bf897b93103e79cc8bd9a823c039c0ca095cc3ac5f5"
        );
        assert!(normalized_request(Operation::RunSubmit, &["s"], &[]).is_err());
        assert!(
            normalized_request(
                Operation::RunSubmit,
                &["s"],
                &[("profile", "extension"), ("input", "hello")]
            )
            .is_err()
        );
        assert!(normalized_request(Operation::RunSnapshot, &["s"], &[]).is_err());
        let huge = "x".repeat(MAX_NORMALIZED_BYTES);
        assert!(
            normalized_request(
                Operation::RunSubmit,
                &["s"],
                &[("input", &huge), ("profile", "extension")]
            )
            .is_err()
        );
    }

    #[test]
    fn tombstone_filter_matches_the_pinned_fnv_vector() {
        let mut filter = ExpiredOperations::default();
        filter.mark("op-1");
        assert_eq!(ExpiredOperations::indexes("op-1"), [2844, 2553, 2262]);
        assert_eq!(filter.bits[282], 0x40);
        assert_eq!(filter.bits[319], 0x02);
        assert_eq!(filter.bits[355], 0x10);
        assert_eq!(
            hex_encode(&sha256(&filter.bits)),
            "cb01d6501cf9327169f59edb4e1b2b52e71bb522e4f57dc829f2cbc4775fa43f"
        );
        assert!(filter.contains("op-1"));
        assert!(!filter.contains("op-2"));
        let decoded = ExpiredOperations::from_hex(&filter.to_hex()).unwrap();
        assert_eq!(decoded.bits, filter.bits);
        assert!(ExpiredOperations::from_hex("00").is_err());
    }

    #[test]
    fn scope_cap_floor_retirement_and_correlation_lifecycle() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let mut tokens = Vec::with_capacity(MAX_SCOPES);
        for generation in 1..=MAX_SCOPES as u64 {
            tokens.push(
                control
                    .issue(GrantSpec {
                        generation,
                        expires_ms: 100_000,
                        ..spec(0)
                    })
                    .unwrap(),
            );
        }
        assert!(matches!(
            control.issue(GrantSpec {
                generation: 33,
                expires_ms: 100_000,
                ..spec(0)
            }),
            Err(ControlError::Limit)
        ));
        let first_scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert!(!control.inspect_scope(&first_scope).unwrap().retired);
        assert!(matches!(
            control.retire_scope(&first_scope),
            Err(ControlError::Conflict)
        ));
        assert!(control.revoke(&tokens[0]));
        control.retire_scope(&first_scope).unwrap();
        assert!(control.inspect_scope(&first_scope).unwrap().retired);
        assert!(matches!(
            control.issue(GrantSpec {
                generation: 1,
                expires_ms: 100_000,
                ..spec(0)
            }),
            Err(ControlError::Conflict)
        ));
        let replacement = control
            .issue(GrantSpec {
                principal: "other-principal".into(),
                generation: 1,
                expires_ms: 100_000,
                ..spec(0)
            })
            .unwrap();
        assert!(control.discover(&replacement, &installation()).is_ok());

        let token = tokens[MAX_SCOPES - 1].clone();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: MAX_SCOPES as u64,
        };
        let OperationReceipt::Reserved(mut ticket) = control
            .begin_operation_correlated(
                &token,
                &installation(),
                Operation::RunSubmit,
                "corr-1",
                b"normalized",
                OperationCorrelation {
                    session: Some("session-one".into()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("new receipt");
        };
        ticket
            .correlate(OperationCorrelation {
                session: None,
                run: Some("run-one".into()),
            })
            .unwrap();
        let pending = control.inspect_operation(&scope, "corr-1").unwrap();
        assert_eq!(pending.state, ReceiptInspection::Pending);
        assert_eq!(pending.correlation.session.as_deref(), Some("session-one"));
        assert_eq!(pending.correlation.run.as_deref(), Some("run-one"));
        ticket.finish(Some((201, b"body".to_vec()))).unwrap();
        let finished = control.inspect_operation(&scope, "corr-1").unwrap();
        assert_eq!(finished.state, ReceiptInspection::Finished { status: 201 });
        assert!(matches!(
            control.reconcile_operation(
                &scope,
                "corr-1",
                ReconcileOutcome::Unknown,
                OperationCorrelation::default()
            ),
            Err(ControlError::Conflict)
        ));
        let dropped = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "drop-1",
                b"x",
            )
            .unwrap();
        let OperationReceipt::Reserved(dropped) = dropped else {
            panic!("fresh receipt");
        };
        drop(dropped);
        assert!(control.revoke(&token));
        assert!(matches!(
            control.retire_scope(&scope),
            Err(ControlError::Conflict)
        ));
        control
            .reconcile_operation(
                &scope,
                "drop-1",
                ReconcileOutcome::ObservedEffect,
                OperationCorrelation {
                    session: None,
                    run: Some("run-two".into()),
                },
            )
            .unwrap();
        let reconciled = control.inspect_operation(&scope, "drop-1").unwrap();
        assert_eq!(
            reconciled.state,
            ReceiptInspection::Reconciled {
                outcome: ReconcileOutcome::ObservedEffect
            }
        );
        assert_eq!(reconciled.correlation.run.as_deref(), Some("run-two"));
        control.retire_scope(&scope).unwrap();
        assert!(control.inspect_scope(&scope).unwrap().retired);
    }

    #[cfg(unix)]
    fn private_dir(label: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "nxa-control-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        fs::canonicalize(path).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn durable_reopen_preserves_floors_correlation_and_requires_pending_reconcile() {
        let directory = private_dir("reopen");
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(1_000).unwrap();
        let spec = GrantSpec {
            generation: 1,
            operations: BTreeSet::from([
                Operation::SessionCreate,
                Operation::RunSubmit,
                Operation::RunCancel,
                Operation::RunSnapshot,
            ]),
            expires_ms: 100_000,
            ..spec(0)
        };
        let token = control.issue(spec.clone()).unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let normalized = normalized_request(
            Operation::RunSubmit,
            &["session-one"],
            &[("input", "secret prompt body"), ("profile", "extension")],
        )
        .unwrap();
        let OperationReceipt::Reserved(mut ticket) = control
            .begin_operation_correlated(
                &token,
                &installation(),
                Operation::RunSubmit,
                "done-1",
                &normalized,
                OperationCorrelation {
                    session: Some("session-one".into()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("pending");
        };
        ticket
            .correlate(OperationCorrelation {
                session: None,
                run: Some("run-one".into()),
            })
            .unwrap();
        ticket
            .finish(Some((201, b"response body secret".to_vec())))
            .unwrap();
        let text = fs::read_to_string(directory.join("receipts.v1.json")).unwrap();
        assert!(!text.contains(&token));
        assert!(!text.contains("secret prompt body"));
        assert!(!text.contains("response body secret"));
        drop(control);

        let reopened = ExtensionControl::open(&directory).unwrap();
        assert_eq!(reopened.now_ms(), 1_000);
        assert!(matches!(
            reopened.issue(spec.clone()),
            Err(ControlError::Conflict)
        ));
        let done = reopened.inspect_operation(&scope, "done-1").unwrap();
        assert_eq!(done.state, ReceiptInspection::Finished { status: 201 });
        assert_eq!(done.correlation.run.as_deref(), Some("run-one"));
        assert!(reopened.inspect_scope(&scope).unwrap().operations.len() == 1);
        drop(reopened);

        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        let second = control
            .issue(GrantSpec {
                generation: 2,
                ..spec.clone()
            })
            .unwrap();
        let second_scope = OperationScope {
            generation: 2,
            ..scope.clone()
        };
        let normalized = normalized_request(
            Operation::RunSubmit,
            &["session-two"],
            &[("input", "held"), ("profile", "extension")],
        )
        .unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation_correlated(
                &second,
                &installation(),
                Operation::RunSubmit,
                "crash-1",
                &normalized,
                OperationCorrelation {
                    session: Some("session-two".into()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("pending");
        };
        std::mem::forget(ticket);
        drop(control);
        // Simulate an interrupted process: its pending file survives and the
        // stale lock must be removed by the operator only after inspection.
        fs::remove_file(directory.join("control.lock")).unwrap();

        let reopened = Arc::new(ExtensionControl::open(&directory).unwrap());
        let crashed = reopened
            .inspect_operation(&second_scope, "crash-1")
            .unwrap();
        assert_eq!(crashed.state, ReceiptInspection::Interrupted);
        assert_eq!(crashed.correlation.session.as_deref(), Some("session-two"));
        reopened
            .reconcile_operation(
                &second_scope,
                "crash-1",
                ReconcileOutcome::ObservedEffect,
                OperationCorrelation {
                    session: None,
                    run: Some("run-found".into()),
                },
            )
            .unwrap();
        drop(reopened);
        let reopened = ExtensionControl::open(&directory).unwrap();
        let reconciled = reopened
            .inspect_operation(&second_scope, "crash-1")
            .unwrap();
        assert_eq!(
            reconciled.state,
            ReceiptInspection::Reconciled {
                outcome: ReconcileOutcome::ObservedEffect
            }
        );
        assert_eq!(reconciled.correlation.run.as_deref(), Some("run-found"));
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn durable_clock_lock_and_document_validation_fail_closed() {
        let directory = private_dir("clock");
        use std::os::unix::fs::PermissionsExt;
        let control = ExtensionControl::open(&directory).unwrap();
        control.set_now(1_000).unwrap();
        assert!(matches!(control.set_now(999), Err(ControlError::Conflict)));
        let token = control
            .issue(GrantSpec {
                expires_ms: 1_500,
                ..spec(0)
            })
            .unwrap();
        control.set_now(1_500).unwrap();
        assert!(matches!(
            control.discover(&token, &installation()),
            Err(ControlError::Expired)
        ));
        assert!(matches!(
            control.set_now(1_400),
            Err(ControlError::Conflict)
        ));
        assert!(matches!(
            control.discover(&token, &installation()),
            Err(ControlError::Expired)
        ));
        assert!(ExtensionControl::open(&directory).is_err());
        drop(control);
        assert!(!directory.join("control.lock").exists());
        let reopened = ExtensionControl::open(&directory).unwrap();
        assert_eq!(reopened.now_ms(), 1_500);
        assert!(matches!(
            reopened.set_now(1_400),
            Err(ControlError::Conflict)
        ));
        drop(reopened);

        let unknown_dir = private_dir("unknown-version");
        fs::write(
            unknown_dir.join("receipts.v1.json"),
            r#"{"version":2,"clock_high_water_ms":0,"floors":[],"scopes":[]}"#,
        )
        .unwrap();
        let before = fs::read(unknown_dir.join("receipts.v1.json")).unwrap();
        assert!(ExtensionControl::open(&unknown_dir).is_err());
        assert_eq!(
            fs::read(unknown_dir.join("receipts.v1.json")).unwrap(),
            before
        );
        assert!(!unknown_dir.join("control.lock").exists());
        fs::write(unknown_dir.join("receipts.v1.json"), "{bad json").unwrap();
        assert!(ExtensionControl::open(&unknown_dir).is_err());
        fs::remove_file(unknown_dir.join("receipts.v1.json")).unwrap();
        fs::set_permissions(&unknown_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ExtensionControl::open(&unknown_dir).is_err());
        fs::remove_dir_all(unknown_dir).unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn durable_write_failures_degrade_and_never_fabricate_success() {
        for failure in [
            WriteFailure::Temp,
            WriteFailure::FileSync,
            WriteFailure::Rename,
            WriteFailure::DirSync,
        ] {
            let directory = private_dir(&format!("write-{failure:?}"));
            let control = Arc::new(ExtensionControl::open(&directory).unwrap());
            control.set_now(100).unwrap();
            let token = control.issue(spec(100)).unwrap();
            control.inner.lock().unwrap().fail_write = Some(failure);
            let error = match control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "fail-1",
                b"normalized",
            ) {
                Err(error) => error,
                Ok(_) => panic!("durable failure must not reserve"),
            };
            assert_eq!(error, ControlError::Storage);
            assert!(control.inner.lock().unwrap().degraded);
            assert!(matches!(
                control.begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "fail-1",
                    b"normalized",
                ),
                Err(ControlError::Storage)
            ));
            assert!(matches!(
                control.begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "fail-2",
                    b"normalized",
                ),
                Err(ControlError::Storage)
            ));
            assert!(matches!(control.set_now(101), Err(ControlError::Storage)));
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            let scope = OperationScope {
                principal: "planner".into(),
                installation: installation(),
                generation: 1,
            };
            let inspected = reopened.inspect_scope(&scope).unwrap();
            assert!(inspected.operations.iter().all(|operation| {
                operation.operation_id != "fail-1"
                    || operation.state == ReceiptInspection::Interrupted
            }));
            drop(reopened);
            fs::remove_dir_all(directory).unwrap();
        }

        let directory = private_dir("finish-failure");
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(100).unwrap();
        let token = control.issue(spec(100)).unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "finish-1",
                b"normalized",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        control.inner.lock().unwrap().fail_write = Some(WriteFailure::Rename);
        assert_eq!(
            ticket
                .finish(Some((201, b"success body".to_vec())))
                .unwrap_err(),
            ControlError::Storage
        );
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert_eq!(
            control.inspect_operation(&scope, "finish-1").unwrap().state,
            ReceiptInspection::Interrupted
        );
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        assert_eq!(
            reopened
                .inspect_operation(&scope, "finish-1")
                .unwrap()
                .state,
            ReceiptInspection::Interrupted
        );
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn receipt_byte_bounds_refuse_oversized_additions_and_keep_slot_unresolved() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 100_000,
                ..spec(0)
            })
            .unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "big-1",
                b"big-one",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        ticket.finish(Some((201, vec![b'a'; 70 * 1024]))).unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "big-2",
                b"big-two",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        assert!(matches!(
            ticket.finish(Some((201, vec![b'b'; 70 * 1024]))),
            Err(ControlError::Limit)
        ));
        assert_eq!(
            control.inspect_operation(&scope, "big-2").unwrap().state,
            ReceiptInspection::Interrupted
        );
    }

    #[test]
    fn concurrent_identical_operations_reserve_one_admission() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 100_000,
                ..spec(0)
            })
            .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(0);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
        let first = {
            let control = Arc::clone(&control);
            let token = token.clone();
            std::thread::spawn(move || {
                let reserved = control
                    .begin_operation(
                        &token,
                        &installation(),
                        Operation::RunSubmit,
                        "same-1",
                        b"same",
                    )
                    .unwrap();
                entered_tx.send(()).unwrap();
                release_rx
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                match reserved {
                    OperationReceipt::Reserved(ticket) => {
                        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
                    }
                    OperationReceipt::Replay { .. } => panic!("first caller must reserve"),
                }
            })
        };
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "same-1",
                b"same",
            ),
            Err(ControlError::Conflict)
        ));
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "same-1",
                b"changed",
            ),
            Err(ControlError::Conflict)
        ));
        assert!(matches!(
            control.begin_operation(
                &"a".repeat(64),
                &installation(),
                Operation::RunSubmit,
                "same-1",
                b"same",
            ),
            Err(ControlError::Unauthorized)
        ));
        release_tx.send(()).unwrap();
        first.join().unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "same-1",
                b"same",
            ),
            Ok(OperationReceipt::Replay { status: 201, .. })
        ));
        assert_eq!(control.retained_receipt_count(), 1);
    }

    #[test]
    fn unresolved_entries_retain_capacity_until_reconciled_and_expired() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: RECEIPT_TTL_MS * 5,
                ..spec(0)
            })
            .unwrap();
        let mut tickets = Vec::new();
        for index in 1..=MAX_RECEIPTS {
            let OperationReceipt::Reserved(ticket) = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    &format!("held-{index}"),
                    b"held",
                )
                .unwrap()
            else {
                panic!("fresh pending");
            };
            tickets.push(ticket);
        }
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "overflow",
                b"new",
            ),
            Err(ControlError::Limit)
        ));
        control.set_now(RECEIPT_TTL_MS * 2).unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "overflow",
                b"new",
            ),
            Err(ControlError::Limit)
        ));
        drop(tickets.pop());
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "overflow",
                b"new",
            ),
            Err(ControlError::Limit)
        ));
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        control
            .reconcile_operation(
                &scope,
                "held-32",
                ReconcileOutcome::Unknown,
                OperationCorrelation::default(),
            )
            .unwrap();
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "overflow",
                b"new",
            ),
            Err(ControlError::Limit)
        ));
        control.set_now(RECEIPT_TTL_MS * 3).unwrap();
        assert!(
            control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "overflow",
                    b"new",
                )
                .is_ok()
        );
    }

    #[test]
    fn global_ledger_receipt_budget_is_bounded_across_scopes() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let mut limited = false;
        for generation in 1..=15u64 {
            let token = control
                .issue(GrantSpec {
                    generation,
                    operations: BTreeSet::from([Operation::RunSubmit]),
                    expires_ms: 100_000,
                    ..spec(0)
                })
                .unwrap();
            let OperationReceipt::Reserved(ticket) = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    &format!("global-{generation}"),
                    b"global",
                )
                .unwrap()
            else {
                panic!("pending");
            };
            match ticket.finish(Some((201, vec![b'g'; 70 * 1024]))) {
                Ok(()) => {}
                Err(ControlError::Limit) => {
                    limited = true;
                    break;
                }
                Err(error) => panic!("unexpected {error:?}"),
            }
        }
        assert!(limited, "aggregate 1 MiB ledger budget must refuse excess");
        let total: usize = control
            .inner
            .lock()
            .unwrap()
            .scopes
            .values()
            .map(|scope| scope.receipt_bytes())
            .sum();
        assert!(total <= MAX_LEDGER_BYTES);
    }

    #[cfg(unix)]
    #[test]
    fn durable_issue_retire_reconcile_and_compaction_failures_degrade() {
        use std::os::unix::fs::symlink;

        let directory = private_dir("extra-failures");
        let symlink_path = directory.with_file_name(format!(
            "{}-link",
            directory.file_name().unwrap().to_string_lossy()
        ));
        symlink(&directory, &symlink_path).unwrap();
        assert!(ExtensionControl::open(&symlink_path).is_err());
        fs::remove_file(&symlink_path).unwrap();

        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(1_000).unwrap();
        control.inner.lock().unwrap().fail_write = Some(WriteFailure::Temp);
        assert!(matches!(
            control.issue(spec(1000)),
            Err(ControlError::Storage)
        ));
        assert!(control.inner.lock().unwrap().degraded);
        drop(control);
        fs::remove_dir_all(&directory).unwrap();

        let directory = private_dir("reconcile-failure");
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(100).unwrap();
        let token = control.issue(spec(100)).unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "interrupt-1",
                b"body",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        drop(ticket);
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        control.inner.lock().unwrap().fail_write = Some(WriteFailure::Temp);
        assert!(matches!(
            control.reconcile_operation(
                &scope,
                "interrupt-1",
                ReconcileOutcome::Unknown,
                OperationCorrelation::default()
            ),
            Err(ControlError::Storage)
        ));
        assert_eq!(
            control
                .inspect_operation(&scope, "interrupt-1")
                .unwrap()
                .state,
            ReceiptInspection::Interrupted
        );
        drop(control);
        let reopened = Arc::new(ExtensionControl::open(&directory).unwrap());
        reopened
            .reconcile_operation(
                &scope,
                "interrupt-1",
                ReconcileOutcome::Unknown,
                OperationCorrelation::default(),
            )
            .unwrap();
        reopened.retire_scope(&scope).unwrap();
        drop(reopened);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn newer_generation_retires_old_live_grant_and_delayed_admission() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let old = control.issue(spec(0)).unwrap();
        control
            .bind_session(
                &old,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let scoped = control
            .authorize_session(&old, &installation(), Operation::RunSubmit, "session-one")
            .unwrap();
        let mut reservation = control.reserve_run(&scoped).unwrap();
        let new = control
            .issue(GrantSpec {
                generation: 2,
                expires_ms: 1000,
                ..spec(0)
            })
            .unwrap();
        assert!(matches!(
            control.discover(&old, &installation()),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            control.authorize(&old, &installation(), Operation::RunSubmit),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            control.authorize_session(&old, &installation(), Operation::RunSubmit, "session-one"),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            reservation.admit(),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(scoped.recheck(), Err(ControlError::Unauthorized)));
        let old_scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert!(!control.inspect_scope(&old_scope).unwrap().retired);
        assert!(control.discover(&new, &installation()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn floor_cap_is_enforced_before_write_and_inconsistent_scopes_fail_open() {
        let directory = private_dir("floor-cap");
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(0).unwrap();
        for index in 1..=MAX_FLOORS {
            let installation = format!("{index:064x}");
            let principal = format!("p{index}");
            let token = control
                .issue(GrantSpec {
                    principal: principal.clone(),
                    installation: installation.clone(),
                    generation: 1,
                    expires_ms: 1_000_000,
                    ..spec(0)
                })
                .unwrap();
            assert!(control.revoke(&token));
            control
                .retire_scope(&OperationScope {
                    principal,
                    installation,
                    generation: 1,
                })
                .unwrap();
        }
        assert!(matches!(
            control.issue(GrantSpec {
                principal: "overflow".into(),
                installation: "f".repeat(64),
                generation: 1,
                expires_ms: 1_000_000,
                ..spec(0)
            }),
            Err(ControlError::Limit)
        ));
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        assert_eq!(reopened.inner.lock().unwrap().floors.len(), MAX_FLOORS);
        drop(reopened);
        fs::remove_dir_all(&directory).unwrap();

        let inconsistent = private_dir("inconsistent-scope");
        let filter = "0".repeat(1024);
        let installation = "a".repeat(64);
        let document = format!(
            r#"{{"version":1,"clock_high_water_ms":100,"floors":[{{"principal":"planner","installation":"{installation}","generation":1}}],"scopes":[{{"principal":"planner","installation":"{installation}","generation":2,"project":"p","models":["m"],"allowed_operations":["run.submit"],"max_sessions":1,"max_runs":2,"expires_ms":1000,"expired_operations":"{filter}","receipts":[]}}]}}"#
        );
        fs::write(inconsistent.join("receipts.v1.json"), document).unwrap();
        assert!(ExtensionControl::open(&inconsistent).is_err());
        fs::remove_file(inconsistent.join("receipts.v1.json")).unwrap();
        let no_floor = format!(
            r#"{{"version":1,"clock_high_water_ms":100,"floors":[],"scopes":[{{"principal":"planner","installation":"{installation}","generation":1,"project":"p","models":["m"],"allowed_operations":["run.submit"],"max_sessions":1,"max_runs":2,"expires_ms":1000,"expired_operations":"{filter}","receipts":[]}}]}}"#
        );
        fs::write(inconsistent.join("receipts.v1.json"), no_floor).unwrap();
        assert!(ExtensionControl::open(&inconsistent).is_err());
        fs::remove_dir_all(inconsistent).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn revision_one_fixture_and_path_lock_ownership_are_strict() {
        use std::os::unix::fs::PermissionsExt;

        let directory = private_dir("fixture");
        let installation = "a".repeat(64);
        let filter = "0".repeat(1024);
        let digest = "0".repeat(64);
        let document = format!(
            r#"{{"version":1,"clock_high_water_ms":100,"floors":[{{"principal":"planner","installation":"{installation}","generation":2}}],"scopes":[{{"principal":"planner","installation":"{installation}","generation":2,"project":"p","models":["m"],"allowed_operations":["run.submit"],"max_sessions":1,"max_runs":2,"expires_ms":1000,"expired_operations":"{filter}","receipts":[{{"id":"op-1","digest":"{digest}","created_ms":50,"resolved_ms":60,"state":"finished","status":201,"correlation":{{"session":"session-one","run":"run-one"}}}}]}}]}}"#
        );
        fs::write(directory.join("receipts.v1.json"), document).unwrap();
        let control = ExtensionControl::open(&directory).unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation.clone(),
            generation: 2,
        };
        let operation = control.inspect_operation(&scope, "op-1").unwrap();
        assert_eq!(operation.state, ReceiptInspection::Finished { status: 201 });
        assert_eq!(operation.correlation.run.as_deref(), Some("run-one"));
        assert!(matches!(
            control.issue(GrantSpec {
                principal: "planner".into(),
                installation: installation.clone(),
                generation: 2,
                expires_ms: 1000,
                ..spec(0)
            }),
            Err(ControlError::Conflict)
        ));

        // A stale writer must not unlink a newer lock now living at the path.
        let lock_path = directory.join("control.lock");
        fs::remove_file(&lock_path).unwrap();
        let second = ExtensionControl::open(&directory).unwrap();
        assert!(lock_path.exists());
        drop(control);
        assert!(lock_path.exists(), "stale handle must not remove new lock");
        assert!(ExtensionControl::open(&directory).is_err());
        drop(second);
        assert!(!lock_path.exists());
        fs::remove_dir_all(&directory).unwrap();

        // Symlinked parent/trailing-slash paths are not canonical and fail.
        let outer = private_dir("symlink-outer");
        let real = private_dir("symlink-real");
        let sub = real.join("sub");
        fs::create_dir(&sub).unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
        let link = outer.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(ExtensionControl::open(&link).is_err());
        assert!(ExtensionControl::open(link.join("sub")).is_err());
        let trailing = format!("{}/", link.display());
        assert!(ExtensionControl::open(&trailing).is_err());
        fs::remove_dir_all(outer).unwrap();
        fs::remove_dir_all(real).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn memory_and_durable_modes_have_parity_for_receipt_lifecycle() {
        let directory = private_dir("parity");
        let memory = Arc::new(ExtensionControl::new());
        let durable = Arc::new(ExtensionControl::open(&directory).unwrap());
        for control in [&memory, &durable] {
            control.set_now(10).unwrap();
        }
        let mut outcomes = Vec::new();
        for control in [&memory, &durable] {
            let token = control
                .issue(GrantSpec {
                    expires_ms: 10_000_000,
                    ..spec(10)
                })
                .unwrap();
            let normalized = normalized_request(
                Operation::RunSubmit,
                &["session-one"],
                &[("input", "hello"), ("profile", "extension")],
            )
            .unwrap();
            let OperationReceipt::Reserved(mut ticket) = control
                .begin_operation_correlated(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "op-1",
                    &normalized,
                    OperationCorrelation {
                        session: Some("session-one".into()),
                        run: None,
                    },
                )
                .unwrap()
            else {
                panic!("pending");
            };
            ticket
                .correlate(OperationCorrelation {
                    session: None,
                    run: Some("run-one".into()),
                })
                .unwrap();
            ticket.finish(Some((201, b"accepted".to_vec()))).unwrap();
            let replay = match control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "op-1",
                    &normalized,
                )
                .unwrap()
            {
                OperationReceipt::Replay { status, body } => (status, body),
                OperationReceipt::Reserved(_) => panic!("must replay"),
            };
            let conflict = matches!(
                control.begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "op-1",
                    b"changed",
                ),
                Err(ControlError::Conflict)
            );
            let scope = OperationScope {
                principal: "planner".into(),
                installation: installation(),
                generation: 1,
            };
            let inspection = control.inspect_operation(&scope, "op-1").unwrap();
            control.set_now(10 + RECEIPT_TTL_MS).unwrap();
            let expired = matches!(
                control.begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "op-1",
                    &normalized,
                ),
                Err(ControlError::Expired)
            );
            let expired_state = control.inspect_operation(&scope, "op-1").unwrap().state;
            outcomes.push((replay, conflict, inspection, expired, expired_state));
        }
        assert_eq!(outcomes[0], outcomes[1]);
        assert!(outcomes[0].3);
        assert_eq!(outcomes[0].4, ReceiptInspection::Expired);
        drop(durable);
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    fn durable_test_control(directory: &Path) -> (Arc<ExtensionControl>, String) {
        let control = Arc::new(ExtensionControl::open(directory).unwrap());
        control.set_now(100).unwrap();
        let token = control
            .issue(GrantSpec {
                expires_ms: 1_000_000,
                ..spec(100)
            })
            .unwrap();
        (control, token)
    }

    #[cfg(unix)]
    #[test]
    fn durable_failure_matrix_covers_mutations_and_reopen() {
        for (stage_index, failure) in [
            WriteFailure::Temp,
            WriteFailure::FileSync,
            WriteFailure::Rename,
            WriteFailure::DirSync,
        ]
        .into_iter()
        .enumerate()
        {
            let scope = OperationScope {
                principal: "planner".into(),
                installation: installation(),
                generation: 1,
            };
            let tag = |name: &str| format!("matrix-{name}-{stage_index}");

            // issue()
            let directory = private_dir(&tag("issue"));
            let control = Arc::new(ExtensionControl::open(&directory).unwrap());
            control.set_now(100).unwrap();
            control.inner.lock().unwrap().fail_write = Some(failure);
            assert!(matches!(
                control.issue(spec(100)),
                Err(ControlError::Storage)
            ));
            assert!(control.inner.lock().unwrap().degraded);
            drop(control);
            ExtensionControl::open(&directory).unwrap();
            fs::remove_dir_all(directory).unwrap();

            // correlation checkpoint
            let directory = private_dir(&tag("correlate"));
            let (control, token) = durable_test_control(&directory);
            let OperationReceipt::Reserved(mut ticket) = control
                .begin_operation_correlated(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "corr-fail",
                    b"body",
                    OperationCorrelation {
                        session: Some("session-one".into()),
                        run: None,
                    },
                )
                .unwrap()
            else {
                panic!("pending");
            };
            control.inner.lock().unwrap().fail_write = Some(failure);
            assert_eq!(
                ticket
                    .correlate(OperationCorrelation {
                        session: None,
                        run: Some("run-one".into())
                    })
                    .unwrap_err(),
                ControlError::Storage
            );
            assert!(control.inner.lock().unwrap().degraded);
            assert_eq!(
                control
                    .inspect_operation(&scope, "corr-fail")
                    .unwrap()
                    .state,
                ReceiptInspection::Interrupted
            );
            drop(ticket);
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            assert_eq!(
                reopened
                    .inspect_operation(&scope, "corr-fail")
                    .unwrap()
                    .state,
                ReceiptInspection::Interrupted
            );
            drop(reopened);
            fs::remove_dir_all(directory).unwrap();

            // finished completion
            let directory = private_dir(&tag("finished"));
            let (control, token) = durable_test_control(&directory);
            let OperationReceipt::Reserved(ticket) = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "finish-fail",
                    b"body",
                )
                .unwrap()
            else {
                panic!("pending");
            };
            control.inner.lock().unwrap().fail_write = Some(failure);
            assert_eq!(
                ticket
                    .finish(Some((201, b"success body".to_vec())))
                    .unwrap_err(),
                ControlError::Storage
            );
            assert!(control.inner.lock().unwrap().degraded);
            assert_eq!(
                control
                    .inspect_operation(&scope, "finish-fail")
                    .unwrap()
                    .state,
                ReceiptInspection::Interrupted
            );
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            let state = reopened
                .inspect_operation(&scope, "finish-fail")
                .unwrap()
                .state;
            assert!(matches!(
                state,
                ReceiptInspection::Interrupted | ReceiptInspection::Finished { .. }
            ));
            drop(reopened);
            fs::remove_dir_all(directory).unwrap();

            // interrupted transition on drop
            let directory = private_dir(&tag("interrupted"));
            let (control, token) = durable_test_control(&directory);
            let OperationReceipt::Reserved(ticket) = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "drop-fail",
                    b"body",
                )
                .unwrap()
            else {
                panic!("pending");
            };
            control.inner.lock().unwrap().fail_write = Some(failure);
            drop(ticket);
            assert!(control.inner.lock().unwrap().degraded);
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            assert_eq!(
                reopened
                    .inspect_operation(&scope, "drop-fail")
                    .unwrap()
                    .state,
                ReceiptInspection::Interrupted
            );
            drop(reopened);
            fs::remove_dir_all(directory).unwrap();

            // reconcile()
            let directory = private_dir(&tag("reconcile"));
            let (control, token) = durable_test_control(&directory);
            let OperationReceipt::Reserved(ticket) = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "reconcile-fail",
                    b"body",
                )
                .unwrap()
            else {
                panic!("pending");
            };
            drop(ticket);
            control.inner.lock().unwrap().fail_write = Some(failure);
            assert_eq!(
                control
                    .reconcile_operation(
                        &scope,
                        "reconcile-fail",
                        ReconcileOutcome::Unknown,
                        OperationCorrelation::default()
                    )
                    .unwrap_err(),
                ControlError::Storage
            );
            assert!(control.inner.lock().unwrap().degraded);
            assert_eq!(
                control
                    .inspect_operation(&scope, "reconcile-fail")
                    .unwrap()
                    .state,
                ReceiptInspection::Interrupted
            );
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            let state = reopened
                .inspect_operation(&scope, "reconcile-fail")
                .unwrap()
                .state;
            assert!(matches!(
                state,
                ReceiptInspection::Interrupted | ReceiptInspection::Reconciled { .. }
            ));
            drop(reopened);
            fs::remove_dir_all(directory).unwrap();

            // expiry compaction
            let directory = private_dir(&tag("compaction"));
            let (control, token) = durable_test_control(&directory);
            let OperationReceipt::Reserved(ticket) = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "old-op",
                    b"body",
                )
                .unwrap()
            else {
                panic!("pending");
            };
            ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
            control.set_now(RECEIPT_TTL_MS + 1_000).unwrap();
            control.inner.lock().unwrap().fail_write = Some(failure);
            assert!(matches!(
                control.begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "new-op",
                    b"new",
                ),
                Err(ControlError::Storage)
            ));
            assert!(control.inner.lock().unwrap().degraded);
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            let old_state = reopened.inspect_operation(&scope, "old-op").unwrap().state;
            assert!(matches!(
                old_state,
                ReceiptInspection::Expired | ReceiptInspection::Finished { .. }
            ));
            match reopened.inspect_operation(&scope, "new-op") {
                Ok(operation) => assert_eq!(operation.state, ReceiptInspection::Interrupted),
                Err(ControlError::Conflict) => {}
                Err(error) => panic!("unexpected {error:?}"),
            }
            drop(reopened);
            fs::remove_dir_all(directory).unwrap();

            // retire_scope()
            let directory = private_dir(&tag("retire"));
            let (control, token) = durable_test_control(&directory);
            assert!(control.revoke(&token));
            control.inner.lock().unwrap().fail_write = Some(failure);
            assert_eq!(
                control.retire_scope(&scope).unwrap_err(),
                ControlError::Storage
            );
            assert!(control.inner.lock().unwrap().degraded);
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            let _ = reopened.inspect_scope(&scope).unwrap();
            drop(reopened);
            fs::remove_dir_all(directory).unwrap();

            // durable set_now()
            let directory = private_dir(&tag("clock"));
            let control = Arc::new(ExtensionControl::open(&directory).unwrap());
            control.set_now(100).unwrap();
            control.inner.lock().unwrap().fail_write = Some(failure);
            assert_eq!(control.set_now(200).unwrap_err(), ControlError::Storage);
            assert_eq!(control.now_ms(), 100);
            assert!(control.inner.lock().unwrap().degraded);
            drop(control);
            let reopened = ExtensionControl::open(&directory).unwrap();
            assert!(reopened.now_ms() == 100 || reopened.now_ms() == 200);
            reopened.set_now(200).unwrap();
            drop(reopened);
            fs::remove_dir_all(&directory).unwrap();
        }
    }

    #[test]
    fn expired_receipts_in_other_scopes_free_global_capacity() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let body = MAX_RECEIPT_BYTES - (96 + "old-1".len() + 32);
        for generation in 1..=8u64 {
            let token = control
                .issue(GrantSpec {
                    generation,
                    operations: BTreeSet::from([Operation::RunSubmit]),
                    expires_ms: 10_000_000,
                    ..spec(0)
                })
                .unwrap();
            let OperationReceipt::Reserved(ticket) = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "old-1",
                    b"old",
                )
                .unwrap()
            else {
                panic!("fresh scope receipt");
            };
            ticket.finish(Some((201, vec![b'a'; body]))).unwrap();
        }
        let fresh = control
            .issue(GrantSpec {
                principal: "fresh-principal".into(),
                generation: 1,
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 10_000_000,
                ..spec(0)
            })
            .unwrap();
        assert!(matches!(
            control.begin_operation(
                &fresh,
                &installation(),
                Operation::RunSubmit,
                "new-1",
                b"new",
            ),
            Err(ControlError::Limit)
        ));
        control.set_now(RECEIPT_TTL_MS + 1).unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &fresh,
                &installation(),
                Operation::RunSubmit,
                "new-1",
                b"new",
            )
            .unwrap()
        else {
            panic!("expired scopes release global capacity");
        };
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        assert_eq!(control.retained_receipt_count(), 1);
    }

    #[test]
    fn retired_generation_cannot_revive_after_memory_clock_rewind() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                generation: 1,
                expires_ms: 100,
                ..spec(0)
            })
            .unwrap();
        control
            .bind_session(
                &token,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        control.set_now(100).unwrap();
        control.retire_scope(&scope).unwrap();
        control.set_now(0).unwrap();
        assert!(matches!(
            control.discover(&token, &installation()),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            control.authorize(&token, &installation(), Operation::RunSubmit),
            Err(ControlError::Unauthorized)
        ));
        assert!(matches!(
            control.authorize_session(&token, &installation(), Operation::RunSubmit, "session-one"),
            Err(ControlError::Unauthorized)
        ));
        assert!(control.inspect_scope(&scope).unwrap().retired);
    }

    #[test]
    fn retiring_scope_drops_revoked_grant_records_and_keeps_floor() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                generation: 1,
                expires_ms: 100,
                ..spec(0)
            })
            .unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert!(control.revoke(&token));
        control.retire_scope(&scope).unwrap();
        assert!(matches!(
            control.inspect(&token),
            Err(ControlError::Unauthorized)
        ));
        assert!(control.inspect_scope(&scope).unwrap().retired);
        assert!(matches!(
            control.issue(GrantSpec {
                generation: 1,
                expires_ms: 200,
                ..spec(0)
            }),
            Err(ControlError::Conflict)
        ));
    }

    #[test]
    fn rejected_correlation_merge_and_tombstone_hits_fail_atomically() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 10_000_000,
                ..spec(0)
            })
            .unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation_correlated(
                &token,
                &installation(),
                Operation::RunSubmit,
                "corr-atomic",
                b"body",
                OperationCorrelation {
                    session: None,
                    run: Some("run-one".into()),
                },
            )
            .unwrap()
        else {
            panic!("pending");
        };
        drop(ticket);
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert!(matches!(
            control.reconcile_operation(
                &scope,
                "corr-atomic",
                ReconcileOutcome::Unknown,
                OperationCorrelation {
                    session: Some("session-one".into()),
                    run: Some("run-two".into()),
                },
            ),
            Err(ControlError::Conflict)
        ));
        let inspected = control.inspect_operation(&scope, "corr-atomic").unwrap();
        assert_eq!(inspected.correlation.session, None);
        assert_eq!(inspected.correlation.run.as_deref(), Some("run-one"));

        {
            let mut inner = control.inner.lock().unwrap();
            let record = inner.scopes.get_mut(&scope).unwrap();
            record.expired_operations.mark("forced-false-positive");
        }
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "forced-false-positive",
                b"never",
            ),
            Err(ControlError::Expired)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn durable_open_rejects_non_0700_unknown_fields_oversized_and_symlink_files() {
        use std::os::unix::fs::PermissionsExt;

        let directory = private_dir("open-hardening");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o300)).unwrap();
        assert!(ExtensionControl::open(&directory).is_err());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();

        let ledger = directory.join("receipts.v1.json");
        let unknown =
            r#"{"version":1,"clock_high_water_ms":0,"floors":[],"scopes":[],"extra":true}"#;
        fs::write(&ledger, unknown).unwrap();
        assert!(ExtensionControl::open(&directory).is_err());
        assert_eq!(fs::read_to_string(&ledger).unwrap(), unknown);
        assert!(!directory.join("control.lock").exists());
        fs::remove_file(&ledger).unwrap();

        fs::write(&ledger, vec![b' '; MAX_LEDGER_BYTES + 1]).unwrap();
        assert!(ExtensionControl::open(&directory).is_err());
        assert!(!directory.join("control.lock").exists());
        fs::remove_file(&ledger).unwrap();

        let target = directory.join("target.json");
        fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, &ledger).unwrap();
        assert!(ExtensionControl::open(&directory).is_err());
        assert!(!directory.join("control.lock").exists());
        fs::remove_file(&ledger).unwrap();
        fs::remove_file(&target).unwrap();

        let sub = directory.join("sub");
        fs::create_dir(&sub).unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(ExtensionControl::open(sub.join("..")).is_err());
        assert!(
            ExtensionControl::open(format!("{}/", directory.display())).is_err(),
            "trailing separator alias must fail open"
        );
        assert!(
            ExtensionControl::open(directory.join(".")).is_err(),
            "interior dot alias must fail open"
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn correlation_checkpoint_reserves_bounds_and_fits_complete_ids() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 10_000_000,
                ..spec(0)
            })
            .unwrap();
        let session = "s".repeat(64);
        let run = "r".repeat(64);
        let OperationReceipt::Reserved(mut ticket) = control
            .begin_operation_correlated(
                &token,
                &installation(),
                Operation::RunSubmit,
                "fits-1",
                b"body",
                OperationCorrelation {
                    session: Some(session.clone()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("pending");
        };
        ticket
            .correlate(OperationCorrelation {
                session: None,
                run: Some(run.clone()),
            })
            .unwrap();
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let inspected = control.inspect_operation(&scope, "fits-1").unwrap();
        assert_eq!(
            inspected.correlation.session.as_deref(),
            Some(session.as_str())
        );
        assert_eq!(inspected.correlation.run.as_deref(), Some(run.as_str()));

        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 10_000_000,
                ..spec(0)
            })
            .unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "old-1",
                b"old",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        ticket.finish(Some((201, vec![b'a'; 130_742]))).unwrap();
        let result = control.begin_operation_correlated(
            &token,
            &installation(),
            Operation::RunSubmit,
            "new-1",
            b"new",
            OperationCorrelation {
                session: Some(session),
                run: None,
            },
        );
        if let Ok(OperationReceipt::Reserved(mut ticket)) = result {
            assert_eq!(
                ticket
                    .correlate(OperationCorrelation {
                        session: None,
                        run: Some(run),
                    })
                    .unwrap_err(),
                ControlError::Limit
            );
        } else {
            assert!(matches!(result, Err(ControlError::Limit)));
        }
        assert!(
            control
                .inner
                .lock()
                .unwrap()
                .scopes
                .values()
                .all(|scope| scope.receipt_bytes() <= MAX_RECEIPT_BYTES)
        );

        // The pending receipt's initial reservation covers its full
        // correlation and response headroom even when the scope is filled to
        // within that reservation; exceeding the response reserve still fails.
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 10_000_000,
                ..spec(0)
            })
            .unwrap();
        let OperationReceipt::Reserved(mut pending) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "new-1",
                b"new",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        let OperationReceipt::Reserved(fill) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "fill-1",
                b"fill",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        let pending_reserved = 96 + 5 + 32 + RECEIPT_CORRELATION_RESERVE + RECEIPT_RESPONSE_RESERVE;
        let fill_base = 96 + 6 + 32;
        let body = MAX_RECEIPT_BYTES - pending_reserved - fill_base - 64;
        fill.finish(Some((201, vec![b'f'; body]))).unwrap();
        pending
            .correlate(OperationCorrelation {
                session: Some("s".repeat(64)),
                run: Some("r".repeat(64)),
            })
            .unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert_eq!(
            control
                .inner
                .lock()
                .unwrap()
                .scopes
                .values()
                .map(ScopeLedger::receipt_bytes)
                .sum::<usize>(),
            MAX_RECEIPT_BYTES - 64
        );
        assert!(matches!(
            pending.finish(Some((201, vec![b'r'; RECEIPT_RESPONSE_RESERVE + 100]))),
            Err(ControlError::Limit)
        ));
        let inspected = control.inspect_operation(&scope, "new-1").unwrap();
        assert_eq!(inspected.state, ReceiptInspection::Interrupted);
    }

    #[test]
    fn pending_receipts_reserve_response_and_correlation_headroom_before_admission() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 100_000,
                ..spec(0)
            })
            .unwrap();
        let old_base = 96 + "old-1".len() + 32;
        let pending_reserved =
            |id: &str| 96 + id.len() + 32 + RECEIPT_CORRELATION_RESERVE + RECEIPT_RESPONSE_RESERVE;
        let old_body = MAX_RECEIPT_BYTES - old_base - pending_reserved("a") - 500;
        let OperationReceipt::Reserved(old) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "old-1",
                b"old",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        old.finish(Some((201, vec![b'o'; old_body]))).unwrap();
        let OperationReceipt::Reserved(pending) = control
            .begin_operation(&token, &installation(), Operation::RunSubmit, "a", b"a")
            .unwrap()
        else {
            panic!("pending");
        };
        assert!(matches!(
            control.begin_operation(&token, &installation(), Operation::RunSubmit, "b", b"b",),
            Err(ControlError::Limit)
        ));
        pending
            .finish(Some((201, vec![b'a'; RECEIPT_RESPONSE_RESERVE + 88])))
            .unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert_eq!(
            control.inspect_operation(&scope, "a").unwrap().state,
            ReceiptInspection::Finished { status: 201 }
        );
        assert!(
            control
                .inner
                .lock()
                .unwrap()
                .scopes
                .values()
                .all(|scope| scope.receipt_bytes() <= MAX_RECEIPT_BYTES)
        );
    }

    #[test]
    fn reconciliation_respects_receipt_bounds_atomically() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(0).unwrap();
        let token = control
            .issue(GrantSpec {
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 10_000_000,
                ..spec(0)
            })
            .unwrap();
        let OperationReceipt::Reserved(interrupted) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "b",
                b"interrupted",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        drop(interrupted);
        let OperationReceipt::Reserved(finished) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "a",
                b"finished",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        let body = MAX_RECEIPT_BYTES - (96 + 1 + 32) - (96 + 1 + 32);
        finished.finish(Some((201, vec![b'a'; body]))).unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert_eq!(
            control
                .reconcile_operation(
                    &scope,
                    "b",
                    ReconcileOutcome::Unknown,
                    OperationCorrelation {
                        session: Some("s".repeat(64)),
                        run: Some("r".repeat(64)),
                    },
                )
                .unwrap_err(),
            ControlError::Limit
        );
        let inspected = control.inspect_operation(&scope, "b").unwrap();
        assert_eq!(inspected.state, ReceiptInspection::Interrupted);
        assert_eq!(inspected.correlation, OperationCorrelation::default());
        assert_eq!(
            control
                .inner
                .lock()
                .unwrap()
                .scopes
                .get(&scope)
                .unwrap()
                .receipt_bytes(),
            MAX_RECEIPT_BYTES
        );
    }

    #[test]
    fn receipt_read_is_separately_authorized_and_bound_to_exact_scope_and_session() {
        assert_eq!(
            Operation::parse("receipt.read"),
            Some(Operation::ReceiptRead)
        );
        assert_eq!(Operation::ReceiptRead.as_str(), "receipt.read");
        assert!(normalized_request(Operation::ReceiptRead, &[], &[]).is_err());

        let control = Arc::new(ExtensionControl::new());
        control.set_now(10).unwrap();
        let original = control.issue(spec(10)).unwrap();
        control
            .bind_session(
                &original,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let normalized = normalized_request(
            Operation::RunSubmit,
            &["session-one"],
            &[("input", "secret prompt"), ("profile", "extension")],
        )
        .unwrap();
        let OperationReceipt::Reserved(mut ticket) = control
            .begin_operation_correlated(
                &original,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                &normalized,
                OperationCorrelation {
                    session: Some("session-one".into()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("fresh receipt");
        };
        ticket
            .correlate(OperationCorrelation {
                session: None,
                run: Some("run-one".into()),
            })
            .unwrap();
        ticket
            .finish(Some((201, b"response-body-secret".to_vec())))
            .unwrap();
        assert_eq!(
            control
                .authorize_session(
                    &original,
                    &installation(),
                    Operation::ReceiptRead,
                    "session-one"
                )
                .err(),
            Some(ControlError::Forbidden)
        );

        let reader = control
            .issue(GrantSpec {
                generation: 2,
                operations: BTreeSet::from([Operation::ReceiptRead, Operation::SessionRestore]),
                max_sessions: 2,
                expires_ms: 1_000_000,
                ..spec(10)
            })
            .unwrap();
        for session in ["session-one", "session-two"] {
            control
                .bind_session(&reader, &installation(), Operation::SessionRestore, session)
                .unwrap();
        }
        let scoped = control
            .authorize_session(
                &reader,
                &installation(),
                Operation::ReceiptRead,
                "session-one",
            )
            .unwrap();
        let old_scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let read = scoped.read_receipt(&old_scope, "op-1").unwrap();
        assert_eq!(
            read,
            ReceiptRead {
                state: ReceiptInspection::Finished { status: 201 },
                correlation: Some(OperationCorrelation {
                    session: Some("session-one".into()),
                    run: Some("run-one".into()),
                }),
            }
        );
        let debug = format!("{read:?}");
        assert!(!debug.contains("response-body-secret"));
        assert!(!debug.contains("secret prompt"));

        let other_session = control
            .authorize_session(
                &reader,
                &installation(),
                Operation::ReceiptRead,
                "session-two",
            )
            .unwrap();
        assert_eq!(
            other_session.read_receipt(&old_scope, "op-1").unwrap_err(),
            ControlError::Forbidden
        );
        assert_eq!(
            scoped
                .read_receipt(
                    &OperationScope {
                        principal: "intruder".into(),
                        ..old_scope.clone()
                    },
                    "op-1"
                )
                .unwrap_err(),
            ControlError::Forbidden
        );
        assert_eq!(
            scoped
                .read_receipt(
                    &OperationScope {
                        installation: "b".repeat(64),
                        ..old_scope.clone()
                    },
                    "op-1"
                )
                .unwrap_err(),
            ControlError::Forbidden
        );
        assert_eq!(
            scoped
                .read_receipt(
                    &OperationScope {
                        generation: 99,
                        ..old_scope.clone()
                    },
                    "op-1"
                )
                .unwrap_err(),
            ControlError::Conflict
        );
        assert_eq!(
            scoped.read_receipt(&old_scope, "missing").unwrap_err(),
            ControlError::Conflict
        );
        assert_eq!(
            scoped.read_receipt(&old_scope, "bad id").unwrap_err(),
            ControlError::Invalid
        );

        let other_project = control
            .issue(GrantSpec {
                generation: 3,
                project: "project-b".into(),
                operations: BTreeSet::from([Operation::ReceiptRead, Operation::SessionRestore]),
                max_sessions: 1,
                expires_ms: 1_000_000,
                ..spec(10)
            })
            .unwrap();
        control
            .bind_session(
                &other_project,
                &installation(),
                Operation::SessionRestore,
                "session-one",
            )
            .unwrap();
        let project_scoped = control
            .authorize_session(
                &other_project,
                &installation(),
                Operation::ReceiptRead,
                "session-one",
            )
            .unwrap();
        assert_eq!(
            project_scoped.read_receipt(&old_scope, "op-1").unwrap_err(),
            ControlError::Forbidden
        );
    }

    #[test]
    fn receipt_read_exposes_safe_states_and_expires_without_redispatch() {
        let control = Arc::new(ExtensionControl::new());
        control.set_now(10).unwrap();
        let grant = control
            .issue(GrantSpec {
                operations: BTreeSet::from([
                    Operation::SessionCreate,
                    Operation::RunSubmit,
                    Operation::ReceiptRead,
                ]),
                expires_ms: 10_000_000,
                ..spec(10)
            })
            .unwrap();
        control
            .bind_session(
                &grant,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let scoped = control
            .authorize_session(
                &grant,
                &installation(),
                Operation::ReceiptRead,
                "session-one",
            )
            .unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let normalized = normalized_request(
            Operation::RunSubmit,
            &["session-one"],
            &[("input", "private prompt"), ("profile", "extension")],
        )
        .unwrap();
        let correlation = OperationCorrelation {
            session: Some("session-one".into()),
            run: None,
        };

        let OperationReceipt::Reserved(pending) = control
            .begin_operation_correlated(
                &grant,
                &installation(),
                Operation::RunSubmit,
                "op-pending",
                &normalized,
                correlation.clone(),
            )
            .unwrap()
        else {
            panic!("fresh pending receipt");
        };
        assert_eq!(
            scoped.read_receipt(&scope, "op-pending").unwrap(),
            ReceiptRead {
                state: ReceiptInspection::Pending,
                correlation: Some(correlation.clone()),
            }
        );
        drop(pending);
        assert_eq!(
            scoped.read_receipt(&scope, "op-pending").unwrap(),
            ReceiptRead {
                state: ReceiptInspection::Interrupted,
                correlation: Some(correlation.clone()),
            }
        );
        control
            .reconcile_operation(
                &scope,
                "op-pending",
                ReconcileOutcome::Unknown,
                OperationCorrelation {
                    session: None,
                    run: Some("run-reconciled".into()),
                },
            )
            .unwrap();
        assert_eq!(
            scoped.read_receipt(&scope, "op-pending").unwrap(),
            ReceiptRead {
                state: ReceiptInspection::Reconciled {
                    outcome: ReconcileOutcome::Unknown,
                },
                correlation: Some(OperationCorrelation {
                    session: Some("session-one".into()),
                    run: Some("run-reconciled".into()),
                }),
            }
        );

        let OperationReceipt::Reserved(mut finished) = control
            .begin_operation_correlated(
                &grant,
                &installation(),
                Operation::RunSubmit,
                "op-finished",
                &normalized,
                correlation,
            )
            .unwrap()
        else {
            panic!("fresh finished receipt");
        };
        finished
            .correlate(OperationCorrelation {
                session: None,
                run: Some("run-finished".into()),
            })
            .unwrap();
        finished
            .finish(Some((202, b"response-body-secret".to_vec())))
            .unwrap();
        let expected = ReceiptRead {
            state: ReceiptInspection::Finished { status: 202 },
            correlation: Some(OperationCorrelation {
                session: Some("session-one".into()),
                run: Some("run-finished".into()),
            }),
        };
        assert_eq!(
            scoped.read_receipt(&scope, "op-finished").unwrap(),
            expected
        );
        assert_eq!(
            scoped.read_receipt(&scope, "op-finished").unwrap(),
            expected
        );
        let OperationReceipt::Replay { status, body } = control
            .begin_operation(
                &grant,
                &installation(),
                Operation::RunSubmit,
                "op-finished",
                &normalized,
            )
            .unwrap()
        else {
            panic!("lookup must leave the retained receipt replayable");
        };
        assert_eq!(status, 202);
        assert_eq!(body, b"response-body-secret");
        assert!(!format!("{expected:?}").contains("response-body-secret"));

        control.set_now(10 + RECEIPT_TTL_MS).unwrap();
        control
            .inner
            .lock()
            .unwrap()
            .scopes
            .get_mut(&scope)
            .unwrap()
            .expired_operations
            .mark("unbound-expiration");
        assert_eq!(
            scoped
                .read_receipt(&scope, "unbound-expiration")
                .unwrap_err(),
            ControlError::Conflict
        );
        for operation_id in ["op-finished", "op-pending"] {
            assert_eq!(
                scoped.read_receipt(&scope, operation_id).unwrap(),
                ReceiptRead {
                    state: ReceiptInspection::Expired,
                    correlation: None,
                }
            );
        }
        assert_eq!(
            control
                .begin_operation(
                    &grant,
                    &installation(),
                    Operation::RunSubmit,
                    "op-finished",
                    &normalized,
                )
                .err(),
            Some(ControlError::Expired)
        );
    }

    #[cfg(unix)]
    #[test]
    fn durable_receipt_read_after_reopen_requires_new_authorized_reader() {
        let directory = private_dir("receipt-read");
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(10).unwrap();
        let original = control
            .issue(GrantSpec {
                expires_ms: 1_000_000,
                ..spec(10)
            })
            .unwrap();
        control
            .bind_session(
                &original,
                &installation(),
                Operation::SessionCreate,
                "session-one",
            )
            .unwrap();
        let normalized = normalized_request(
            Operation::RunSubmit,
            &["session-one"],
            &[("input", "durable secret prompt"), ("profile", "extension")],
        )
        .unwrap();
        let OperationReceipt::Reserved(mut ticket) = control
            .begin_operation_correlated(
                &original,
                &installation(),
                Operation::RunSubmit,
                "op-durable",
                &normalized,
                OperationCorrelation {
                    session: Some("session-one".into()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("fresh durable receipt");
        };
        ticket
            .correlate(OperationCorrelation {
                session: None,
                run: Some("run-durable".into()),
            })
            .unwrap();
        ticket
            .finish(Some((201, b"durable-body-secret".to_vec())))
            .unwrap();
        let ledger = fs::read_to_string(directory.join("receipts.v1.json")).unwrap();
        assert!(!ledger.contains("durable-body-secret"));
        assert!(!ledger.contains("durable secret prompt"));
        drop(control);

        let reopened = Arc::new(ExtensionControl::open(&directory).unwrap());
        let reader = reopened
            .issue(GrantSpec {
                generation: 2,
                operations: BTreeSet::from([Operation::ReceiptRead, Operation::SessionRestore]),
                max_sessions: 1,
                expires_ms: 1_000_000,
                ..spec(10)
            })
            .unwrap();
        reopened
            .bind_session(
                &reader,
                &installation(),
                Operation::SessionRestore,
                "session-one",
            )
            .unwrap();
        let scoped = reopened
            .authorize_session(
                &reader,
                &installation(),
                Operation::ReceiptRead,
                "session-one",
            )
            .unwrap();
        let old_scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        assert_eq!(
            scoped.read_receipt(&old_scope, "op-durable").unwrap(),
            ReceiptRead {
                state: ReceiptInspection::Finished { status: 201 },
                correlation: Some(OperationCorrelation {
                    session: Some("session-one".into()),
                    run: Some("run-durable".into()),
                }),
            }
        );
        drop(scoped);
        drop(reopened);
        fs::remove_dir_all(&directory).unwrap();
    }
}
