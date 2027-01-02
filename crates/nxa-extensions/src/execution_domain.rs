//! Trusted host execution-backend binding for Candidate 3 / 26H.
//!
//! The host registers backend adapters, binds a connection default, and pins
//! each live session to an authoritative backend. Session bindings never
//! fall back to the connection default or local execution after loss.
//! Workspace and process operations delegate only through the exact pinned
//! backend; scoped work is refused when the domain's declared isolation
//! cannot enforce its limits. Stop and cleanup remain available to the exact
//! backend after session authority is revoked.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, Weak};

use nxa_core::{
    EffectState, Evidence, ExecutionStatus, SessionId, ToolCall, ToolContext, ToolOutcome,
};

pub const MAX_EXECUTION_BACKENDS: usize = 16;
pub const MAX_CONNECTION_DEFAULTS: usize = 32;
pub const MAX_SESSION_BINDINGS: usize = 128;
const MAX_IDENTIFIER_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionDomainError {
    InvalidId,
    InvalidDescriptor,
    AlreadyRegistered,
    AlreadyBound,
    UnknownBackend,
    NoConnectionDefault,
    BackendUnavailable,
    AuthorityLost,
    WrongSession,
    WrongBinding,
    Forbidden,
    InsufficientIsolation,
    Limit,
    Unavailable,
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENTIFIER_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

macro_rules! bounded_id {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, ExecutionDomainError> {
                let value = value.into();
                if !valid_identifier(&value) {
                    return Err(ExecutionDomainError::InvalidId);
                }
                Ok(Self(value))
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

bounded_id!(ExecutionBackendId);
bounded_id!(ConnectionId);
bounded_id!(ProcessId);

/// A report describes an existing domain. It never configures an executor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalPermission {
    Strict,
    Development,
    Unrestricted,
}

/// Reported execution backend kind from Candidate 3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendKind {
    None,
    Local(LocalPermission),
    Container,
    External,
}

impl BackendKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Local(_) => "local",
            Self::Container => "container",
            Self::External => "external",
        }
    }
}

/// Isolation properties a trusted execution domain actually enforces.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IsolationCapabilities {
    pub filesystem_scoped: bool,
    pub process_scoped: bool,
    pub environment_filtered: bool,
    pub network_controlled: bool,
    pub control_authority_separated: bool,
    pub read_only_enforced: bool,
}

impl IsolationCapabilities {
    #[must_use]
    pub fn satisfies(self, requirements: IsolationRequirements) -> bool {
        (!requirements.filesystem_scoped || self.filesystem_scoped)
            && (!requirements.process_scoped || self.process_scoped)
            && (!requirements.environment_filtered || self.environment_filtered)
            && (!requirements.network_controlled || self.network_controlled)
            && (!requirements.control_authority_separated || self.control_authority_separated)
            && (!requirements.read_only_enforced || self.read_only_enforced)
    }
}

/// Caller limits that must be enforced by the selected execution domain.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IsolationRequirements {
    pub filesystem_scoped: bool,
    pub process_scoped: bool,
    pub environment_filtered: bool,
    pub network_controlled: bool,
    pub control_authority_separated: bool,
    pub read_only_enforced: bool,
}

impl IsolationRequirements {
    /// Complete strategy for scoped work. `read_only` adds read-only enforcement.
    #[must_use]
    pub fn scoped(read_only: bool) -> Self {
        Self {
            filesystem_scoped: true,
            process_scoped: true,
            environment_filtered: true,
            network_controlled: true,
            control_authority_separated: true,
            read_only_enforced: read_only,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkAuthority {
    /// Operator-selected local execution. Explicit requirements still apply.
    Operator,
    /// Scoped peer/subject. The domain must enforce the baseline isolation and
    /// every additionally declared requirement.
    Scoped,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionBackendDescriptor {
    pub id: ExecutionBackendId,
    pub kind: BackendKind,
    pub isolation: IsolationCapabilities,
}

impl ExecutionBackendDescriptor {
    pub fn new(
        id: ExecutionBackendId,
        kind: BackendKind,
        isolation: IsolationCapabilities,
    ) -> Self {
        Self {
            id,
            kind,
            isolation,
        }
    }
}

/// Public reporting value. Only `external` carries an opaque backend ID.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionReport {
    pub backend: BackendKind,
    pub backend_id: Option<ExecutionBackendId>,
}

impl ExecutionReport {
    pub fn to_json(&self) -> serde_json::Value {
        let mode = match self.backend {
            BackendKind::Local(LocalPermission::Strict) => Some("strict"),
            BackendKind::Local(LocalPermission::Development) => Some("development"),
            BackendKind::Local(LocalPermission::Unrestricted) => Some("unrestricted"),
            _ => None,
        };
        let mut report =
            serde_json::json!({"backend": self.backend.as_str(), "permission_mode": mode});
        if self.backend == BackendKind::External
            && let Some(id) = &self.backend_id
        {
            report["backend_id"] = id.as_str().into();
        }
        report
    }

    #[must_use]
    pub fn none() -> Self {
        Self {
            backend: BackendKind::None,
            backend_id: None,
        }
    }

    #[must_use]
    pub fn from_descriptor(descriptor: &ExecutionBackendDescriptor) -> Self {
        Self {
            backend: descriptor.kind,
            backend_id: (descriptor.kind == BackendKind::External).then(|| descriptor.id.clone()),
        }
    }
}

/// Raw result returned by a backend process dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessDispatch {
    pub outcome: ToolOutcome,
    pub process: Option<ProcessId>,
}

/// Handle pinned to one session binding and exact backend instance.
pub struct ProcessHandle {
    registry: Weak<Inner>,
    binding_token: u64,
    backend_id: ExecutionBackendId,
    session: SessionId,
    process: ProcessId,
    backend: Arc<dyn ExecutionBackend>,
}

impl ProcessHandle {
    #[must_use]
    pub fn backend_id(&self) -> &ExecutionBackendId {
        &self.backend_id
    }

    #[must_use]
    pub fn session(&self) -> &SessionId {
        &self.session
    }

    #[must_use]
    pub fn process_id(&self) -> &ProcessId {
        &self.process
    }
}

/// Process dispatch outcome plus a pinned handle when the backend started one.
pub struct BoundProcessDispatch {
    pub outcome: ToolOutcome,
    pub handle: Option<ProcessHandle>,
}

/// Trusted host platform adapter. No implementation is provided here.
pub trait ExecutionBackend: Send + Sync {
    fn descriptor(&self) -> ExecutionBackendDescriptor;

    fn dispatch_workspace(
        &self,
        session: &SessionId,
        call: &ToolCall,
        context: &ToolContext,
    ) -> ToolOutcome;

    fn dispatch_process(
        &self,
        session: &SessionId,
        call: &ToolCall,
        context: &ToolContext,
    ) -> ProcessDispatch;

    fn stop_process(&self, session: &SessionId, process: &ProcessId) -> ToolOutcome;

    fn cleanup(&self, session: &SessionId) -> ToolOutcome;

    /// Nonblocking loss report; false denies new dispatch without fallback.
    fn available(&self) -> bool {
        true
    }
}

#[derive(Clone)]
struct BackendRecord {
    descriptor: ExecutionBackendDescriptor,
    backend: Arc<dyn ExecutionBackend>,
}

struct BindingRecord {
    in_flight: Arc<()>,
    session: SessionId,
    backend_id: ExecutionBackendId,
    descriptor: ExecutionBackendDescriptor,
    backend: Arc<dyn ExecutionBackend>,
    authority_lost: bool,
}

struct State {
    backends: BTreeMap<ExecutionBackendId, BackendRecord>,
    lost_backends: BTreeSet<ExecutionBackendId>,
    connection_defaults: BTreeMap<ConnectionId, ExecutionBackendId>,
    bindings: BTreeMap<u64, BindingRecord>,
    sessions: HashMap<SessionId, u64>,
    next_binding: u64,
}

struct Inner {
    state: Mutex<State>,
}

/// Trusted host registry for execution backends and per-session bindings.
#[derive(Clone)]
pub struct ExecutionDomainRegistry {
    inner: Arc<Inner>,
}

impl Default for ExecutionDomainRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecutionDomainRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    backends: BTreeMap::new(),
                    lost_backends: BTreeSet::new(),
                    connection_defaults: BTreeMap::new(),
                    bindings: BTreeMap::new(),
                    sessions: HashMap::new(),
                    next_binding: 1,
                }),
            }),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, ExecutionDomainError> {
        self.inner
            .state
            .lock()
            .map_err(|_| ExecutionDomainError::Unavailable)
    }

    /// Registers a trusted backend. Backends are host-owned adapters, never
    /// peer-supplied implementations.
    pub fn register_backend(
        &self,
        backend: Arc<dyn ExecutionBackend>,
    ) -> Result<ExecutionBackendDescriptor, ExecutionDomainError> {
        // Descriptor access is outside the registry lock.
        let descriptor = backend.descriptor();
        if descriptor.kind == BackendKind::None {
            return Err(ExecutionDomainError::InvalidDescriptor);
        }
        let mut state = self.lock()?;
        if state.backends.len() >= MAX_EXECUTION_BACKENDS {
            return Err(ExecutionDomainError::Limit);
        }
        if state.backends.contains_key(&descriptor.id)
            || state.lost_backends.contains(&descriptor.id)
        {
            return Err(ExecutionDomainError::AlreadyRegistered);
        }
        state.backends.insert(
            descriptor.id.clone(),
            BackendRecord {
                descriptor: descriptor.clone(),
                backend,
            },
        );
        Ok(descriptor)
    }

    /// Sets the negotiated connection default. Existing session bindings are
    /// unaffected; new bindings resolve this value once at creation.
    pub fn set_connection_default(
        &self,
        connection: ConnectionId,
        backend_id: &ExecutionBackendId,
    ) -> Result<(), ExecutionDomainError> {
        let mut state = self.lock()?;
        if !state.backends.contains_key(backend_id) || state.lost_backends.contains(backend_id) {
            return Err(ExecutionDomainError::BackendUnavailable);
        }
        if !state.connection_defaults.contains_key(&connection)
            && state.connection_defaults.len() >= MAX_CONNECTION_DEFAULTS
        {
            return Err(ExecutionDomainError::Limit);
        }
        state
            .connection_defaults
            .insert(connection, backend_id.clone());
        Ok(())
    }

    #[must_use]
    pub fn connection_default(&self, connection: &ConnectionId) -> Option<ExecutionBackendId> {
        self.inner
            .state
            .lock()
            .ok()?
            .connection_defaults
            .get(connection)
            .cloned()
    }

    /// Explicitly binds a live session to an authoritative backend. This may
    /// differ from the connection default.
    pub fn bind_session(
        &self,
        session: SessionId,
        backend_id: &ExecutionBackendId,
    ) -> Result<SessionBinding, ExecutionDomainError> {
        self.bind_session_inner(session, backend_id, None)
    }

    /// Resolves the connection default once and pins it to the session.
    pub fn bind_session_from_default(
        &self,
        session: SessionId,
        connection: &ConnectionId,
    ) -> Result<SessionBinding, ExecutionDomainError> {
        let backend_id = self
            .lock()?
            .connection_defaults
            .get(connection)
            .cloned()
            .ok_or(ExecutionDomainError::NoConnectionDefault)?;
        self.bind_session_inner(session, &backend_id, Some(connection.clone()))
    }

    fn bind_session_inner(
        &self,
        session: SessionId,
        backend_id: &ExecutionBackendId,
        connection: Option<ConnectionId>,
    ) -> Result<SessionBinding, ExecutionDomainError> {
        let mut state = self.lock()?;
        if state.sessions.contains_key(&session) || state.bindings.len() >= MAX_SESSION_BINDINGS {
            return Err(if state.sessions.contains_key(&session) {
                ExecutionDomainError::AlreadyBound
            } else {
                ExecutionDomainError::Limit
            });
        }
        if state.lost_backends.contains(backend_id) {
            return Err(ExecutionDomainError::BackendUnavailable);
        }
        let backend = state
            .backends
            .get(backend_id)
            .cloned()
            .ok_or(ExecutionDomainError::UnknownBackend)?;
        let token = state.next_binding;
        state.next_binding = state
            .next_binding
            .checked_add(1)
            .ok_or(ExecutionDomainError::Limit)?;
        let binding = SessionBinding {
            registry: Arc::downgrade(&self.inner),
            token,
            session: session.clone(),
            backend_id: backend_id.clone(),
            descriptor: backend.descriptor.clone(),
            backend: backend.backend.clone(),
            connection,
        };
        state.bindings.insert(
            token,
            BindingRecord {
                in_flight: Arc::new(()),
                session: session.clone(),
                backend_id: backend_id.clone(),
                descriptor: backend.descriptor,
                backend: backend.backend,
                authority_lost: false,
            },
        );
        state.sessions.insert(session, token);
        Ok(binding)
    }

    /// Marks a backend lost. Existing sessions bound to it deny all new
    /// dispatch without consulting any other backend or connection default.
    pub fn mark_backend_lost(&self, backend_id: &ExecutionBackendId) -> bool {
        let Ok(mut state) = self.lock() else {
            return false;
        };
        if !state.backends.contains_key(backend_id) {
            return false;
        }
        state.lost_backends.insert(backend_id.clone());
        true
    }

    /// Revokes session execution authority. Dispatch is denied; stop and
    /// cleanup remain delegated to the exact pinned backend.
    pub fn revoke_authority(&self, binding: &SessionBinding) -> bool {
        if !binding.registry.ptr_eq(&Arc::downgrade(&self.inner)) {
            return false;
        }
        let Ok(mut state) = self.lock() else {
            return false;
        };
        let Some(record) = state.bindings.get_mut(&binding.token) else {
            return false;
        };
        if record.session != binding.session
            || record.backend_id != binding.backend_id
            || record.descriptor != binding.descriptor
            || !Arc::ptr_eq(&record.backend, &binding.backend)
            || record.authority_lost
        {
            return false;
        }
        record.authority_lost = true;
        true
    }

    /// Release after cleanup. Refuse reuse while a backend call is in flight.
    pub fn unbind_session(&self, binding: &SessionBinding) -> bool {
        if !binding.registry.ptr_eq(&Arc::downgrade(&self.inner)) {
            return false;
        }
        let Ok(mut state) = self.lock() else {
            return false;
        };
        let matches = state.bindings.get(&binding.token).is_some_and(|record| {
            Arc::strong_count(&record.in_flight) == 1
                && record.session == binding.session
                && record.backend_id == binding.backend_id
                && record.descriptor == binding.descriptor
                && Arc::ptr_eq(&record.backend, &binding.backend)
        });
        if !matches {
            return false;
        }
        state.bindings.remove(&binding.token);
        if state.sessions.get(&binding.session) == Some(&binding.token) {
            state.sessions.remove(&binding.session);
        }
        true
    }
}

fn static_outcome(
    status: ExecutionStatus,
    effect: EffectState,
    evidence: Evidence,
    message: &'static str,
) -> ToolOutcome {
    ToolOutcome::new(status, effect, evidence, message, false)
        .expect("static execution domain outcome builds")
}

fn withheld(message: &'static str) -> ToolOutcome {
    static_outcome(
        ExecutionStatus::Failed,
        EffectState::Unknown,
        Evidence::Uncertain,
        message,
    )
}

fn bounded(outcome: ToolOutcome, context: &ToolContext) -> ToolOutcome {
    match outcome.enforce_budget(context.output_budget_bytes()) {
        Ok(outcome) => outcome,
        Err(_) => withheld("execution backend output could not be bounded"),
    }
}

/// Authoritative binding for one live session instance.
#[derive(Clone)]
pub struct SessionBinding {
    registry: Weak<Inner>,
    token: u64,
    session: SessionId,
    backend_id: ExecutionBackendId,
    descriptor: ExecutionBackendDescriptor,
    backend: Arc<dyn ExecutionBackend>,
    connection: Option<ConnectionId>,
}

impl SessionBinding {
    #[must_use]
    pub fn session(&self) -> &SessionId {
        &self.session
    }

    #[must_use]
    pub fn backend_id(&self) -> &ExecutionBackendId {
        &self.backend_id
    }

    #[must_use]
    pub fn descriptor(&self) -> &ExecutionBackendDescriptor {
        &self.descriptor
    }

    #[must_use]
    pub fn connection(&self) -> Option<&ConnectionId> {
        self.connection.as_ref()
    }

    #[must_use]
    pub fn report(&self) -> ExecutionReport {
        ExecutionReport::from_descriptor(&self.descriptor)
    }

    fn binding_matches(&self, record: &BindingRecord) -> bool {
        record.session == self.session
            && record.backend_id == self.backend_id
            && record.descriptor == self.descriptor
            && Arc::ptr_eq(&record.backend, &self.backend)
    }

    fn pin(&self, dispatch: bool) -> Result<Arc<()>, ExecutionDomainError> {
        let inner = self
            .registry
            .upgrade()
            .ok_or(ExecutionDomainError::Unavailable)?;
        let state = inner
            .state
            .lock()
            .map_err(|_| ExecutionDomainError::Unavailable)?;
        let record = state
            .bindings
            .get(&self.token)
            .ok_or(ExecutionDomainError::AuthorityLost)?;
        if !self.binding_matches(record) || (dispatch && record.authority_lost) {
            return Err(ExecutionDomainError::AuthorityLost);
        }
        if dispatch && state.lost_backends.contains(&self.backend_id) {
            return Err(ExecutionDomainError::BackendUnavailable);
        }
        Ok(record.in_flight.clone())
    }

    fn dispatch_pre(
        &self,
        call: &ToolCall,
        authority: WorkAuthority,
        requirements: IsolationRequirements,
        context: &ToolContext,
        process: bool,
    ) -> Result<Arc<()>, ExecutionDomainError> {
        if context.session() != Some(&self.session) || context.run() != Some(call.run()) {
            return Err(ExecutionDomainError::WrongSession);
        }
        if context.check_active().is_err() {
            return Err(ExecutionDomainError::AuthorityLost);
        }
        self.pin(true)?;
        let isolation = self.descriptor.isolation;
        if authority == WorkAuthority::Scoped
            && self.descriptor.kind == BackendKind::Local(LocalPermission::Unrestricted)
        {
            return Err(ExecutionDomainError::InsufficientIsolation);
        }
        let baseline = match (authority, process) {
            (WorkAuthority::Operator, _) => true,
            (WorkAuthority::Scoped, false) => {
                isolation.filesystem_scoped && isolation.control_authority_separated
            }
            (WorkAuthority::Scoped, true) => {
                isolation.process_scoped
                    && isolation.filesystem_scoped
                    && isolation.network_controlled
                    && isolation.environment_filtered
                    && isolation.control_authority_separated
            }
        };
        if !baseline || !isolation.satisfies(requirements) {
            return Err(ExecutionDomainError::InsufficientIsolation);
        }
        if !self.backend.available() {
            return Err(ExecutionDomainError::BackendUnavailable);
        }
        if context.check_active().is_err() {
            return Err(ExecutionDomainError::AuthorityLost);
        }
        self.pin(true)
    }

    fn dispatch_post(&self) -> bool {
        self.backend.available() && self.pin(true).is_ok()
    }

    /// Delegates exact workspace I/O to the pinned session backend.
    pub fn dispatch_workspace(
        &self,
        call: &ToolCall,
        context: &ToolContext,
        authority: WorkAuthority,
        requirements: IsolationRequirements,
    ) -> Result<ToolOutcome, ExecutionDomainError> {
        let _pin = self.dispatch_pre(call, authority, requirements, context, false)?;
        let outcome = self
            .backend
            .dispatch_workspace(&self.session, call, context);
        if !self.dispatch_post() || context.check_active().is_err() {
            return Ok(withheld(
                "execution authority was lost before workspace result delivery; outcome withheld",
            ));
        }
        Ok(bounded(outcome, context))
    }

    /// Delegates exact process dispatch to the pinned session backend.
    pub fn dispatch_process(
        &self,
        call: &ToolCall,
        context: &ToolContext,
        authority: WorkAuthority,
        requirements: IsolationRequirements,
    ) -> Result<BoundProcessDispatch, ExecutionDomainError> {
        let _pin = self.dispatch_pre(call, authority, requirements, context, true)?;
        let dispatch = self.backend.dispatch_process(&self.session, call, context);
        if !self.dispatch_post() || context.check_active().is_err() {
            if let Some(process) = &dispatch.process {
                self.backend.stop_process(&self.session, process);
            }
            return Ok(BoundProcessDispatch {
                outcome: withheld(
                    "execution authority was lost before process result delivery; outcome withheld",
                ),
                handle: None,
            });
        }
        let handle = dispatch.process.map(|process| ProcessHandle {
            registry: self.registry.clone(),
            binding_token: self.token,
            backend_id: self.backend_id.clone(),
            session: self.session.clone(),
            process,
            backend: Arc::clone(&self.backend),
        });
        Ok(BoundProcessDispatch {
            outcome: bounded(dispatch.outcome, context),
            handle,
        })
    }

    /// Stops a process only through the exact session binding and backend
    /// that dispatched it. This remains available after authority loss.
    pub fn stop_process(
        &self,
        handle: &ProcessHandle,
    ) -> Result<ToolOutcome, ExecutionDomainError> {
        if !handle.registry.ptr_eq(&self.registry)
            || handle.binding_token != self.token
            || handle.session != self.session
            || handle.backend_id != self.backend_id
            || !Arc::ptr_eq(&handle.backend, &self.backend)
        {
            return Err(ExecutionDomainError::WrongBinding);
        }
        let _pin = self.pin(false)?;
        Ok(self.backend.stop_process(&self.session, &handle.process))
    }

    /// Cleans up all resources owned by this session on the exact pinned
    /// backend, including after authority loss.
    pub fn cleanup(&self) -> ToolOutcome {
        let Ok(_pin) = self.pin(false) else {
            return withheld("session binding no longer available for cleanup");
        };
        self.backend.cleanup(&self.session)
    }
}

#[cfg(test)]
mod tests;
