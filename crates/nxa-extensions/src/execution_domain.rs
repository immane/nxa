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
mod tests {
    use super::*;
    use nxa_core::{ApprovedScope, CallId, NormalizedArgs, RunId, ToolId, TurnId};
    #[cfg(unix)]
    use std::collections::HashMap;
    #[cfg(unix)]
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn outcome(content: &str) -> ToolOutcome {
        ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            content,
            false,
        )
        .expect("outcome")
    }

    fn context(session: Option<&SessionId>, budget: usize) -> ToolContext {
        let context = ToolContext::new(
            budget,
            std::time::Duration::ZERO,
            false,
            ApprovedScope::new("project-read").expect("scope"),
        )
        .expect("context");
        match session {
            Some(session) => {
                context.with_source_scope(session.clone(), RunId::new("run-1").expect("run"))
            }
            None => context,
        }
    }

    fn call(name: &str) -> ToolCall {
        ToolCall::new(
            RunId::new("run-1").expect("run"),
            TurnId::new("turn-1").expect("turn"),
            CallId::new("call-1").expect("call"),
            ToolId::new(name, 0).expect("tool"),
            NormalizedArgs::new("{}").expect("args"),
        )
    }

    fn descriptor(
        id: &str,
        kind: BackendKind,
        isolation: IsolationCapabilities,
    ) -> ExecutionBackendDescriptor {
        ExecutionBackendDescriptor::new(
            ExecutionBackendId::new(id).expect("backend id"),
            kind,
            isolation,
        )
    }

    struct FakeBackend {
        descriptor: ExecutionBackendDescriptor,
        available: AtomicBool,
        workspace_calls: AtomicUsize,
        process_calls: AtomicUsize,
        stop_calls: AtomicUsize,
        cleanup_calls: AtomicUsize,
        seen_sessions: Mutex<Vec<String>>,
        process: Option<ProcessId>,
    }

    impl FakeBackend {
        fn new(descriptor: ExecutionBackendDescriptor) -> Self {
            Self {
                descriptor,
                available: AtomicBool::new(true),
                workspace_calls: AtomicUsize::new(0),
                process_calls: AtomicUsize::new(0),
                stop_calls: AtomicUsize::new(0),
                cleanup_calls: AtomicUsize::new(0),
                seen_sessions: Mutex::new(Vec::new()),
                process: Some(ProcessId::new("process-1").expect("process id")),
            }
        }
    }

    impl ExecutionBackend for FakeBackend {
        fn descriptor(&self) -> ExecutionBackendDescriptor {
            self.descriptor.clone()
        }

        fn dispatch_workspace(
            &self,
            session: &SessionId,
            _call: &ToolCall,
            _context: &ToolContext,
        ) -> ToolOutcome {
            self.workspace_calls.fetch_add(1, Ordering::SeqCst);
            self.seen_sessions
                .lock()
                .expect("sessions lock")
                .push(session.as_str().to_owned());
            outcome("workspace ok")
        }

        fn dispatch_process(
            &self,
            session: &SessionId,
            _call: &ToolCall,
            _context: &ToolContext,
        ) -> ProcessDispatch {
            self.process_calls.fetch_add(1, Ordering::SeqCst);
            self.seen_sessions
                .lock()
                .expect("sessions lock")
                .push(session.as_str().to_owned());
            ProcessDispatch {
                outcome: outcome("process started"),
                process: self.process.clone(),
            }
        }

        fn stop_process(&self, session: &SessionId, _process: &ProcessId) -> ToolOutcome {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            self.seen_sessions
                .lock()
                .expect("sessions lock")
                .push(session.as_str().to_owned());
            outcome("stopped")
        }

        fn cleanup(&self, session: &SessionId) -> ToolOutcome {
            self.cleanup_calls.fetch_add(1, Ordering::SeqCst);
            self.seen_sessions
                .lock()
                .expect("sessions lock")
                .push(session.as_str().to_owned());
            outcome("cleaned")
        }

        fn available(&self) -> bool {
            self.available.load(Ordering::SeqCst)
        }
    }

    fn full_isolation() -> IsolationCapabilities {
        IsolationCapabilities {
            filesystem_scoped: true,
            process_scoped: true,
            environment_filtered: true,
            network_controlled: true,
            control_authority_separated: true,
            read_only_enforced: true,
        }
    }

    #[cfg(unix)]
    fn local_failure(message: &str) -> ToolOutcome {
        ToolOutcome::new(
            ExecutionStatus::Failed,
            EffectState::Unknown,
            Evidence::Uncertain,
            message,
            false,
        )
        .expect("local failure outcome builds")
    }

    #[cfg(unix)]
    struct LocalBackend {
        descriptor: ExecutionBackendDescriptor,
        workspace: PathBuf,
        children: Mutex<HashMap<ProcessId, Child>>,
        next_process: AtomicUsize,
        workspace_calls: AtomicUsize,
        process_calls: AtomicUsize,
        stop_calls: AtomicUsize,
        cleanup_calls: AtomicUsize,
        reaped: AtomicUsize,
    }

    #[cfg(unix)]
    impl LocalBackend {
        fn new(descriptor: ExecutionBackendDescriptor, workspace: PathBuf) -> Self {
            Self {
                descriptor,
                workspace,
                children: Mutex::new(HashMap::new()),
                next_process: AtomicUsize::new(0),
                workspace_calls: AtomicUsize::new(0),
                process_calls: AtomicUsize::new(0),
                stop_calls: AtomicUsize::new(0),
                cleanup_calls: AtomicUsize::new(0),
                reaped: AtomicUsize::new(0),
            }
        }
    }

    #[cfg(unix)]
    impl Drop for LocalBackend {
        fn drop(&mut self) {
            // An assertion may fail while the test child is still running.
            for (_, mut child) in self
                .children
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .drain()
            {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = std::fs::remove_dir_all(&self.workspace);
        }
    }

    #[cfg(unix)]
    impl ExecutionBackend for LocalBackend {
        fn descriptor(&self) -> ExecutionBackendDescriptor {
            self.descriptor.clone()
        }

        fn dispatch_workspace(
            &self,
            _session: &SessionId,
            _call: &ToolCall,
            _context: &ToolContext,
        ) -> ToolOutcome {
            self.workspace_calls.fetch_add(1, Ordering::SeqCst);
            let path = self.workspace.join("probe.txt");
            if std::fs::write(&path, b"trusted-local-workspace").is_err() {
                return local_failure("local workspace write failed");
            }
            match std::fs::read_to_string(&path) {
                Ok(text) => outcome(&format!("workspace file: {text}")),
                Err(_) => local_failure("local workspace read failed"),
            }
        }

        fn dispatch_process(
            &self,
            _session: &SessionId,
            _call: &ToolCall,
            _context: &ToolContext,
        ) -> ProcessDispatch {
            self.process_calls.fetch_add(1, Ordering::SeqCst);
            let child = match Command::new("/bin/sleep")
                .arg("30")
                .env_clear()
                .current_dir(&self.workspace)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => child,
                Err(_) => {
                    return ProcessDispatch {
                        outcome: local_failure("local child process failed to start"),
                        process: None,
                    };
                }
            };
            let index = self.next_process.fetch_add(1, Ordering::SeqCst) + 1;
            let process = ProcessId::new(format!("local-child-{index}")).expect("process id");
            let pid = child.id();
            self.children
                .lock()
                .expect("children lock")
                .insert(process.clone(), child);
            ProcessDispatch {
                outcome: outcome(&format!("local child {pid} started")),
                process: Some(process),
            }
        }

        fn stop_process(&self, _session: &SessionId, process: &ProcessId) -> ToolOutcome {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            let Some(mut child) = self.children.lock().expect("children lock").remove(process)
            else {
                return local_failure("local child process is unknown");
            };
            let _ = child.kill();
            if child.wait().is_ok() {
                self.reaped.fetch_add(1, Ordering::SeqCst);
                outcome("local child stopped and reaped")
            } else {
                local_failure("local child could not be reaped")
            }
        }

        fn cleanup(&self, _session: &SessionId) -> ToolOutcome {
            self.cleanup_calls.fetch_add(1, Ordering::SeqCst);
            {
                let mut children = self.children.lock().expect("children lock");
                for (_, mut child) in children.drain() {
                    let _ = child.kill();
                    if child.wait().is_ok() {
                        self.reaped.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
            if std::fs::remove_dir_all(&self.workspace).is_err() && self.workspace.exists() {
                return local_failure("local workspace cleanup failed");
            }
            outcome("local workspace and child resources cleaned")
        }
    }

    #[test]
    fn session_backend_is_distinct_from_mutated_connection_default() {
        let registry = ExecutionDomainRegistry::new();
        let local = Arc::new(FakeBackend::new(descriptor(
            "local-a",
            BackendKind::Local(LocalPermission::Strict),
            IsolationCapabilities::default(),
        )));
        let external = Arc::new(FakeBackend::new(descriptor(
            "external-b",
            BackendKind::External,
            full_isolation(),
        )));
        registry.register_backend(local.clone()).expect("local");
        registry
            .register_backend(external.clone())
            .expect("external");
        let connection = ConnectionId::new("conn-1").expect("connection");
        let local_id = ExecutionBackendId::new("local-a").expect("id");
        let external_id = ExecutionBackendId::new("external-b").expect("id");
        registry
            .set_connection_default(connection.clone(), &local_id)
            .expect("default");
        let session = SessionId::new("session-1").expect("session");
        let binding = registry
            .bind_session_from_default(session.clone(), &connection)
            .expect("binding");
        assert_eq!(binding.backend_id(), &local_id);
        assert_eq!(
            binding.report().to_json(),
            serde_json::json!({"backend":"local","permission_mode":"strict"})
        );
        assert_eq!(binding.report().backend_id, None);
        assert_eq!(
            registry.connection_default(&connection),
            Some(local_id.clone())
        );

        registry
            .set_connection_default(connection.clone(), &external_id)
            .expect("new default");
        let other = SessionId::new("session-2").expect("session");
        let explicit = registry
            .bind_session(other.clone(), &external_id)
            .expect("session backend");
        assert_eq!(explicit.backend_id(), &external_id);
        assert_eq!(explicit.report().backend, BackendKind::External);
        assert_eq!(
            explicit
                .report()
                .backend_id
                .as_ref()
                .map(ExecutionBackendId::as_str),
            Some("external-b")
        );
        let ctx = context(Some(&session), 64);
        binding
            .dispatch_workspace(
                &call("workspace"),
                &ctx,
                WorkAuthority::Operator,
                IsolationRequirements::default(),
            )
            .expect("workspace");
        let ctx2 = context(Some(&other), 64);
        explicit
            .dispatch_workspace(
                &call("workspace"),
                &ctx2,
                WorkAuthority::Operator,
                IsolationRequirements::default(),
            )
            .expect("workspace external");
        assert_eq!(local.workspace_calls.load(Ordering::SeqCst), 1);
        assert_eq!(external.workspace_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            local.seen_sessions.lock().expect("sessions").as_slice(),
            ["session-1"]
        );
        assert_eq!(
            external.seen_sessions.lock().expect("sessions").as_slice(),
            ["session-2"]
        );
    }

    #[test]
    fn backend_loss_never_falls_back_to_connection_default_or_local() {
        let registry = ExecutionDomainRegistry::new();
        let lost = Arc::new(FakeBackend::new(descriptor(
            "lost",
            BackendKind::External,
            full_isolation(),
        )));
        let replacement = Arc::new(FakeBackend::new(descriptor(
            "replacement",
            BackendKind::Local(LocalPermission::Development),
            IsolationCapabilities::default(),
        )));
        registry.register_backend(lost.clone()).expect("lost");
        registry
            .register_backend(replacement.clone())
            .expect("replacement");
        let connection = ConnectionId::new("conn-1").expect("connection");
        let lost_id = ExecutionBackendId::new("lost").expect("id");
        let replacement_id = ExecutionBackendId::new("replacement").expect("id");
        registry
            .set_connection_default(connection.clone(), &lost_id)
            .expect("default");
        let session = SessionId::new("session-1").expect("session");
        let binding = registry
            .bind_session_from_default(session.clone(), &connection)
            .expect("binding");
        assert!(registry.mark_backend_lost(&lost_id));
        registry
            .set_connection_default(connection.clone(), &replacement_id)
            .expect("new default");
        let ctx = context(Some(&session), 64);
        assert_eq!(
            binding.dispatch_workspace(
                &call("workspace"),
                &ctx,
                WorkAuthority::Operator,
                IsolationRequirements::default(),
            ),
            Err(ExecutionDomainError::BackendUnavailable)
        );
        assert_eq!(lost.workspace_calls.load(Ordering::SeqCst), 0);
        assert_eq!(replacement.workspace_calls.load(Ordering::SeqCst), 0);

        let new_session = SessionId::new("session-2").expect("session");
        let new_binding = registry
            .bind_session_from_default(new_session, &connection)
            .expect("new binding");
        assert_eq!(new_binding.backend_id(), &replacement_id);
    }

    #[test]
    fn scoped_work_requires_sufficient_isolation_before_dispatch() {
        let registry = ExecutionDomainRegistry::new();
        let weak = Arc::new(FakeBackend::new(descriptor(
            "narrow",
            BackendKind::Local(LocalPermission::Unrestricted),
            IsolationCapabilities::default(),
        )));
        registry.register_backend(weak.clone()).expect("narrow");
        let narrow_id = ExecutionBackendId::new("narrow").expect("id");
        let session = SessionId::new("session-1").expect("session");
        let binding = registry
            .bind_session(session.clone(), &narrow_id)
            .expect("binding");
        let ctx = context(Some(&session), 64);
        assert!(
            binding
                .dispatch_workspace(
                    &call("workspace"),
                    &ctx,
                    WorkAuthority::Operator,
                    IsolationRequirements::default(),
                )
                .is_ok()
        );
        assert_eq!(
            binding.dispatch_workspace(
                &call("workspace"),
                &ctx,
                WorkAuthority::Scoped,
                IsolationRequirements::scoped(false),
            ),
            Err(ExecutionDomainError::InsufficientIsolation)
        );
        assert_eq!(
            binding
                .dispatch_process(
                    &call("process"),
                    &ctx,
                    WorkAuthority::Scoped,
                    IsolationRequirements::scoped(false),
                )
                .map(|_| ()),
            Err(ExecutionDomainError::InsufficientIsolation)
        );
        assert_eq!(weak.workspace_calls.load(Ordering::SeqCst), 1);
        assert_eq!(weak.process_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn exact_workspace_process_stop_and_cleanup_survive_authority_loss() {
        let registry = ExecutionDomainRegistry::new();
        let backend = Arc::new(FakeBackend::new(descriptor(
            "isolated",
            BackendKind::Container,
            full_isolation(),
        )));
        let other = Arc::new(FakeBackend::new(descriptor(
            "other",
            BackendKind::Local(LocalPermission::Development),
            full_isolation(),
        )));
        registry.register_backend(backend.clone()).expect("backend");
        registry.register_backend(other.clone()).expect("other");
        let id = ExecutionBackendId::new("isolated").expect("id");
        let session = SessionId::new("session-1").expect("session");
        let binding = registry
            .bind_session(session.clone(), &id)
            .expect("binding");
        let ctx = context(Some(&session), 64);
        let workspace = binding
            .dispatch_workspace(
                &call("workspace"),
                &ctx,
                WorkAuthority::Scoped,
                IsolationRequirements::scoped(false),
            )
            .expect("workspace");
        assert_eq!(workspace.status(), ExecutionStatus::Succeeded);
        let process = binding
            .dispatch_process(
                &call("process"),
                &ctx,
                WorkAuthority::Scoped,
                IsolationRequirements::scoped(false),
            )
            .expect("process");
        let handle = process.handle.expect("process handle");
        assert_eq!(handle.session(), &session);
        assert_eq!(handle.backend_id(), &id);
        assert_eq!(handle.process_id().as_str(), "process-1");
        assert_eq!(backend.workspace_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.process_calls.load(Ordering::SeqCst), 1);

        assert!(registry.revoke_authority(&binding));
        assert!(!registry.revoke_authority(&binding));
        assert_eq!(
            binding.dispatch_workspace(
                &call("workspace"),
                &ctx,
                WorkAuthority::Scoped,
                IsolationRequirements::scoped(false),
            ),
            Err(ExecutionDomainError::AuthorityLost)
        );
        assert_eq!(
            binding
                .dispatch_process(
                    &call("process"),
                    &ctx,
                    WorkAuthority::Scoped,
                    IsolationRequirements::scoped(false),
                )
                .map(|_| ()),
            Err(ExecutionDomainError::AuthorityLost)
        );
        assert_eq!(backend.workspace_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.process_calls.load(Ordering::SeqCst), 1);

        let stopped = binding.stop_process(&handle).expect("stop after loss");
        assert_eq!(stopped.status(), ExecutionStatus::Succeeded);
        assert_eq!(backend.stop_calls.load(Ordering::SeqCst), 1);
        let cleaned = binding.cleanup();
        assert_eq!(cleaned.status(), ExecutionStatus::Succeeded);
        assert_eq!(backend.cleanup_calls.load(Ordering::SeqCst), 1);
        assert_eq!(other.workspace_calls.load(Ordering::SeqCst), 0);
        assert_eq!(other.process_calls.load(Ordering::SeqCst), 0);
        assert_eq!(other.stop_calls.load(Ordering::SeqCst), 0);
        assert_eq!(other.cleanup_calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            backend
                .seen_sessions
                .lock()
                .expect("sessions")
                .iter()
                .filter(|seen| seen.as_str() == "session-1")
                .count(),
            4
        );
    }

    #[test]
    fn cross_binding_stop_and_wrong_session_context_are_rejected() {
        let registry = ExecutionDomainRegistry::new();
        let backend = Arc::new(FakeBackend::new(descriptor(
            "isolated",
            BackendKind::Container,
            full_isolation(),
        )));
        registry.register_backend(backend.clone()).expect("backend");
        let id = ExecutionBackendId::new("isolated").expect("id");
        let first_session = SessionId::new("session-1").expect("session");
        let second_session = SessionId::new("session-2").expect("session");
        let first = registry
            .bind_session(first_session.clone(), &id)
            .expect("first");
        let second = registry
            .bind_session(second_session.clone(), &id)
            .expect("second");
        assert_eq!(
            first.dispatch_workspace(
                &call("workspace"),
                &context(None, 64),
                WorkAuthority::Operator,
                IsolationRequirements::default()
            ),
            Err(ExecutionDomainError::WrongSession)
        );
        let ctx = context(Some(&first_session), 64);
        let dispatch = first
            .dispatch_process(
                &call("process"),
                &ctx,
                WorkAuthority::Operator,
                IsolationRequirements::default(),
            )
            .expect("process");
        let handle = dispatch.handle.expect("handle");
        assert_eq!(
            second.stop_process(&handle),
            Err(ExecutionDomainError::WrongBinding)
        );
        assert_eq!(backend.stop_calls.load(Ordering::SeqCst), 0);
        let wrong_ctx = context(Some(&second_session), 64);
        assert_eq!(
            first.dispatch_workspace(
                &call("workspace"),
                &wrong_ctx,
                WorkAuthority::Operator,
                IsolationRequirements::default(),
            ),
            Err(ExecutionDomainError::WrongSession)
        );
        assert!(registry.unbind_session(&first));
        assert_eq!(
            first.dispatch_workspace(
                &call("workspace"),
                &ctx,
                WorkAuthority::Operator,
                IsolationRequirements::default(),
            ),
            Err(ExecutionDomainError::AuthorityLost)
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_backend_pins_workspace_child_and_never_falls_back_after_loss() {
        let workspace = std::env::temp_dir().join(format!(
            "nxa-execution-domain-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir(&workspace).expect("fresh workspace");
        let local = Arc::new(LocalBackend::new(
            descriptor(
                "local-exec",
                BackendKind::External,
                IsolationCapabilities::default(),
            ),
            workspace.clone(),
        ));
        let fallback = Arc::new(FakeBackend::new(descriptor(
            "fallback",
            BackendKind::Local(LocalPermission::Development),
            IsolationCapabilities::default(),
        )));
        let registry = ExecutionDomainRegistry::new();
        registry
            .register_backend(local.clone())
            .expect("local backend");
        registry
            .register_backend(fallback.clone())
            .expect("fallback backend");
        let connection = ConnectionId::new("conn-local").expect("connection");
        let local_id = ExecutionBackendId::new("local-exec").expect("id");
        let fallback_id = ExecutionBackendId::new("fallback").expect("id");
        registry
            .set_connection_default(connection.clone(), &fallback_id)
            .expect("fallback default");
        let session = SessionId::new("session-local").expect("session");
        let binding = registry
            .bind_session(session.clone(), &local_id)
            .expect("binding");
        assert_eq!(binding.backend_id(), &local_id);
        assert_eq!(binding.report().backend, BackendKind::External);
        assert_eq!(binding.report().backend_id.as_ref(), Some(&local_id));
        assert_eq!(
            registry.connection_default(&connection),
            Some(fallback_id.clone())
        );

        let ctx = context(Some(&session), 64);
        let requirements = IsolationRequirements::default();
        let workspace_outcome = binding
            .dispatch_workspace(
                &call("local_workspace"),
                &ctx,
                WorkAuthority::Operator,
                requirements,
            )
            .expect("workspace dispatch");
        assert_eq!(workspace_outcome.status(), ExecutionStatus::Succeeded);
        assert_eq!(
            std::fs::read_to_string(workspace.join("probe.txt")).expect("real workspace file"),
            "trusted-local-workspace"
        );
        assert_eq!(local.workspace_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.workspace_calls.load(Ordering::SeqCst), 0);

        let process = binding
            .dispatch_process(
                &call("local_process"),
                &ctx,
                WorkAuthority::Operator,
                requirements,
            )
            .expect("process dispatch");
        assert_eq!(process.outcome.status(), ExecutionStatus::Succeeded);
        let handle = process.handle.expect("process handle");
        assert_eq!(handle.session(), &session);
        assert_eq!(handle.backend_id(), &local_id);
        assert_eq!(local.process_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            local.children.lock().expect("children lock").len(),
            1,
            "bounded local child is still tracked while running"
        );
        assert_eq!(fallback.process_calls.load(Ordering::SeqCst), 0);

        assert!(registry.mark_backend_lost(&local_id));
        assert_eq!(
            binding.dispatch_workspace(
                &call("local_workspace"),
                &ctx,
                WorkAuthority::Operator,
                requirements,
            ),
            Err(ExecutionDomainError::BackendUnavailable)
        );
        assert_eq!(
            binding
                .dispatch_process(
                    &call("local_process"),
                    &ctx,
                    WorkAuthority::Operator,
                    requirements,
                )
                .map(|_| ()),
            Err(ExecutionDomainError::BackendUnavailable)
        );
        assert_eq!(local.workspace_calls.load(Ordering::SeqCst), 1);
        assert_eq!(local.process_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.workspace_calls.load(Ordering::SeqCst), 0);
        assert_eq!(fallback.process_calls.load(Ordering::SeqCst), 0);

        let stopped = binding.stop_process(&handle).expect("stop after loss");
        assert_eq!(stopped.status(), ExecutionStatus::Succeeded);
        assert_eq!(local.stop_calls.load(Ordering::SeqCst), 1);
        assert_eq!(local.reaped.load(Ordering::SeqCst), 1);
        assert!(local.children.lock().expect("children lock").is_empty());
        assert_eq!(fallback.stop_calls.load(Ordering::SeqCst), 0);

        let cleaned = binding.cleanup();
        assert_eq!(cleaned.status(), ExecutionStatus::Succeeded);
        assert_eq!(local.cleanup_calls.load(Ordering::SeqCst), 1);
        assert!(!workspace.exists(), "cleanup removes the real workspace");
        assert_eq!(fallback.cleanup_calls.load(Ordering::SeqCst), 0);
    }
}
