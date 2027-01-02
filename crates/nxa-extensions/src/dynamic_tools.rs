//! Bounded dynamic tool registration, discovery, removal and pinned admission
//! snapshots.
//!
//! The host supplies principal/lease identity and the tool's access
//! classification. A tool's own description, schema or `allows_run_approval`
//! output is never treated as authority. Each admission snapshot wraps the
//! exact registered port in a [`ToolRegistration`]; dispatch and result
//! delivery recheck the live lease, principal, registration generation and
//! implementation pointer without holding the registry lock across execution.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};

use nxa_core::tool::ToolAvailability;
use nxa_core::{
    ApprovedScope, BackendState, EffectState, Evidence, ExecutionStatus, ToolAccess, ToolCall,
    ToolContext, ToolId, ToolOutcome, ToolPort, ToolRegistration, ToolSpec,
};

pub const MAX_DYNAMIC_TOOLS: usize = 64;
pub const MAX_DYNAMIC_LEASES: usize = 32;
const MAX_IDENTIFIER_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DynamicToolError {
    InvalidOwner,
    LeaseUnavailable,
    Forbidden,
    Limit,
    Unavailable,
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENTIFIER_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Principal and connection binding for one dynamic-tool lease.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ToolOwner {
    principal: String,
    installation: String,
    connection: String,
    epoch: u64,
}

impl ToolOwner {
    pub fn new(
        principal: impl Into<String>,
        installation: impl Into<String>,
        connection: impl Into<String>,
        epoch: u64,
    ) -> Result<Self, DynamicToolError> {
        let principal = principal.into();
        let installation = installation.into();
        let connection = connection.into();
        if !valid_identifier(&principal)
            || !valid_identifier(&installation)
            || !valid_identifier(&connection)
            || epoch == 0
        {
            return Err(DynamicToolError::InvalidOwner);
        }
        Ok(Self {
            principal,
            installation,
            connection,
            epoch,
        })
    }

    #[must_use]
    pub fn principal(&self) -> &str {
        &self.principal
    }

    #[must_use]
    pub fn installation(&self) -> &str {
        &self.installation
    }

    #[must_use]
    pub fn connection(&self) -> &str {
        &self.connection
    }

    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

/// Host-issued dynamic-tool lease. Revocation drops it and every pinned tool
/// derived from it; leases cannot be forged or revalidated after revocation.
#[derive(Clone, Debug)]
pub struct ToolLease {
    id: u64,
    owner: ToolOwner,
    issuer: Arc<()>,
}

impl PartialEq for ToolLease {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.issuer, &other.issuer) && self.id == other.id && self.owner == other.owner
    }
}

impl Eq for ToolLease {}

impl ToolLease {
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    #[must_use]
    pub fn owner(&self) -> &ToolOwner {
        &self.owner
    }
}

/// Metadata returned by discovery; access is the host classification, never
/// inferred from the tool's description or schema.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DynamicToolDescriptor {
    spec: ToolSpec,
    access: ToolAccess,
    generation: u64,
}

impl DynamicToolDescriptor {
    #[must_use]
    pub fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    #[must_use]
    pub fn id(&self) -> &ToolId {
        self.spec.id()
    }

    #[must_use]
    pub fn name(&self) -> &str {
        self.spec.id().name()
    }

    #[must_use]
    pub fn access(&self) -> ToolAccess {
        self.access
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// Immutable registration list for one admitted principal/lease. Pinned
/// handles become invalid when the lease is revoked, the tool is removed, or
/// the same name is replaced.
pub struct DynamicToolSnapshot {
    owner: ToolOwner,
    lease_id: u64,
    descriptors: Vec<DynamicToolDescriptor>,
    registrations: Vec<ToolRegistration>,
}

impl DynamicToolSnapshot {
    #[must_use]
    pub fn owner(&self) -> &ToolOwner {
        &self.owner
    }

    #[must_use]
    pub fn lease_id(&self) -> u64 {
        self.lease_id
    }

    #[must_use]
    pub fn descriptors(&self) -> &[DynamicToolDescriptor] {
        &self.descriptors
    }

    #[must_use]
    pub fn registrations(&self) -> &[ToolRegistration] {
        &self.registrations
    }

    #[must_use]
    pub fn into_registrations(self) -> Vec<ToolRegistration> {
        self.registrations
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.registrations.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.registrations.is_empty()
    }
}

struct Entry {
    token: u64,
    lease_id: u64,
    owner: ToolOwner,
    access: ToolAccess,
    spec: ToolSpec,
    port: Arc<dyn ToolPort + Send + Sync>,
}

struct State {
    issuer: Arc<()>,
    max_tools: usize,
    max_leases: usize,
    next_lease: u64,
    next_token: u64,
    leases: BTreeMap<u64, ToolOwner>,
    tools: BTreeMap<String, Entry>,
}

impl State {
    fn validate_lease(&self, lease: &ToolLease) -> Result<(), DynamicToolError> {
        if Arc::ptr_eq(&self.issuer, &lease.issuer)
            && self.leases.get(&lease.id) == Some(&lease.owner)
        {
            Ok(())
        } else {
            Err(DynamicToolError::LeaseUnavailable)
        }
    }
}

struct Inner {
    state: Mutex<State>,
}

/// Bounded host-owned registry of dynamic tools.
#[derive(Clone)]
pub struct DynamicToolRegistry {
    inner: Arc<Inner>,
}

impl DynamicToolRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(MAX_DYNAMIC_TOOLS, MAX_DYNAMIC_LEASES)
            .expect("static dynamic tool limits are valid")
    }

    pub fn with_limits(max_tools: usize, max_leases: usize) -> Result<Self, DynamicToolError> {
        if max_tools == 0
            || max_tools > MAX_DYNAMIC_TOOLS
            || max_leases == 0
            || max_leases > MAX_DYNAMIC_LEASES
        {
            return Err(DynamicToolError::Limit);
        }
        Ok(Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    issuer: Arc::new(()),
                    max_tools,
                    max_leases,
                    next_lease: 1,
                    next_token: 1,
                    leases: BTreeMap::new(),
                    tools: BTreeMap::new(),
                }),
            }),
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, DynamicToolError> {
        self.inner
            .state
            .lock()
            .map_err(|_| DynamicToolError::Unavailable)
    }

    pub fn issue_lease(&self, owner: ToolOwner) -> Result<ToolLease, DynamicToolError> {
        let mut state = self.lock()?;
        if state.leases.len() >= state.max_leases {
            return Err(DynamicToolError::Limit);
        }
        let id = state.next_lease;
        state.next_lease = state
            .next_lease
            .checked_add(1)
            .ok_or(DynamicToolError::Limit)?;
        state.leases.insert(id, owner.clone());
        Ok(ToolLease {
            id,
            owner,
            issuer: state.issuer.clone(),
        })
    }

    /// Registers or replaces a same-name tool under the same lease.
    /// Replacement always creates a new generation and invalidates pinned
    /// handles from earlier snapshots.
    pub fn register(
        &self,
        lease: &ToolLease,
        port: Arc<dyn ToolPort + Send + Sync>,
        access: ToolAccess,
    ) -> Result<DynamicToolDescriptor, DynamicToolError> {
        {
            let state = self.lock()?;
            state.validate_lease(lease)?;
        }
        // Tool code runs without the registry lock held.
        let spec = port.describe();
        let name = spec.id().name().to_owned();
        // These namespaces carry built-in policy or Plugin v2 semantics even
        // when the corresponding host registration is currently absent.
        if name == "task"
            || ["host_", "delegate_", "plugin_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        {
            return Err(DynamicToolError::Forbidden);
        }
        let mut state = self.lock()?;
        state.validate_lease(lease)?;
        if let Some(existing) = state.tools.get(&name) {
            if existing.lease_id != lease.id || existing.owner != lease.owner {
                return Err(DynamicToolError::Forbidden);
            }
        } else if state.tools.len() >= state.max_tools {
            return Err(DynamicToolError::Limit);
        }
        let token = state.next_token;
        state.next_token = state
            .next_token
            .checked_add(1)
            .ok_or(DynamicToolError::Limit)?;
        let retired = state.tools.insert(
            name,
            Entry {
                token,
                lease_id: lease.id,
                owner: lease.owner.clone(),
                access,
                spec: spec.clone(),
                port,
            },
        );
        drop(state);
        drop(retired);
        Ok(DynamicToolDescriptor {
            spec,
            access,
            generation: token,
        })
    }

    pub fn discover(
        &self,
        lease: &ToolLease,
    ) -> Result<Vec<DynamicToolDescriptor>, DynamicToolError> {
        let state = self.lock()?;
        state.validate_lease(lease)?;
        Ok(state
            .tools
            .values()
            .filter(|entry| entry.lease_id == lease.id && entry.owner == lease.owner)
            .map(|entry| DynamicToolDescriptor {
                spec: entry.spec.clone(),
                access: entry.access,
                generation: entry.token,
            })
            .collect())
    }

    pub fn remove(&self, lease: &ToolLease, name: &str) -> Result<bool, DynamicToolError> {
        let mut state = self.lock()?;
        state.validate_lease(lease)?;
        let owned = state
            .tools
            .get(name)
            .is_some_and(|entry| entry.lease_id == lease.id && entry.owner == lease.owner);
        if owned {
            let retired = state.tools.remove(name);
            drop(state);
            drop(retired);
        }
        Ok(owned)
    }

    /// Revokes a lease and removes every tool registered under it. Returns
    /// false for an unknown or already-revoked lease.
    pub fn revoke_lease(&self, lease: &ToolLease) -> bool {
        let Ok(mut state) = self.lock() else {
            return false;
        };
        if state.validate_lease(lease).is_err() {
            return false;
        }
        state.leases.remove(&lease.id);
        let retired: Vec<_> = state
            .tools
            .extract_if(.., |_, entry| entry.lease_id == lease.id)
            .collect();
        drop(state);
        drop(retired);
        true
    }

    /// Revokes every lease belonging to one principal and returns the number
    /// of removed tools.
    pub fn revoke_principal(&self, principal: &str) -> usize {
        let Ok(mut state) = self.lock() else {
            return 0;
        };
        let revoked_leases: Vec<u64> = state
            .leases
            .iter()
            .filter(|(_, owner)| owner.principal.as_str() == principal)
            .map(|(id, _)| *id)
            .collect();
        for id in &revoked_leases {
            state.leases.remove(id);
        }
        let retired: Vec<_> = state
            .tools
            .extract_if(.., |_, entry| revoked_leases.contains(&entry.lease_id))
            .collect();
        drop(state);
        retired.len()
    }

    pub fn snapshot(&self, lease: &ToolLease) -> Result<DynamicToolSnapshot, DynamicToolError> {
        let state = self.lock()?;
        state.validate_lease(lease)?;
        let weak = Arc::downgrade(&self.inner);
        let mut descriptors = Vec::new();
        let mut registrations = Vec::new();
        for entry in state.tools.values() {
            if entry.lease_id != lease.id || entry.owner != lease.owner {
                continue;
            }
            descriptors.push(DynamicToolDescriptor {
                spec: entry.spec.clone(),
                access: entry.access,
                generation: entry.token,
            });
            let pinned = PinnedTool {
                registry: weak.clone(),
                owner: entry.owner.clone(),
                lease_id: entry.lease_id,
                token: entry.token,
                port: entry.port.clone(),
                spec: entry.spec.clone(),
                access: entry.access,
            };
            registrations.push(ToolRegistration::classified(Arc::new(pinned), entry.access));
        }
        Ok(DynamicToolSnapshot {
            owner: lease.owner.clone(),
            lease_id: lease.id,
            descriptors,
            registrations,
        })
    }
}

impl Default for DynamicToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

fn static_outcome(
    status: ExecutionStatus,
    effect: EffectState,
    evidence: Evidence,
    message: &'static str,
) -> ToolOutcome {
    ToolOutcome::new(status, effect, evidence, message, false)
        .expect("static dynamic tool outcome builds")
}

fn denied(message: &'static str) -> ToolOutcome {
    static_outcome(
        ExecutionStatus::Denied,
        EffectState::NotStarted,
        Evidence::HostObserved,
        message,
    )
}

fn withheld(message: &'static str) -> ToolOutcome {
    static_outcome(
        ExecutionStatus::Failed,
        EffectState::Unknown,
        Evidence::Uncertain,
        message,
    )
}

struct PinnedTool {
    registry: Weak<Inner>,
    owner: ToolOwner,
    lease_id: u64,
    token: u64,
    port: Arc<dyn ToolPort + Send + Sync>,
    spec: ToolSpec,
    access: ToolAccess,
}

impl PinnedTool {
    fn is_current(&self) -> bool {
        let Some(inner) = self.registry.upgrade() else {
            return false;
        };
        let Ok(state) = inner.state.lock() else {
            return false;
        };
        if state.leases.get(&self.lease_id) != Some(&self.owner) {
            return false;
        }
        let Some(entry) = state.tools.get(self.spec.id().name()) else {
            return false;
        };
        entry.token == self.token
            && entry.lease_id == self.lease_id
            && entry.owner == self.owner
            && entry.access == self.access
            && entry.spec == self.spec
            && Arc::ptr_eq(&entry.port, &self.port)
    }
}

impl ToolPort for PinnedTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn acquire_run_lease(&self) -> Result<Option<Box<dyn Send + Sync>>, &'static str> {
        if !self.is_current() {
            return Err("dynamic tool registration is unavailable");
        }
        self.port.acquire_run_lease()
    }

    fn acquire_mode_lease(
        &self,
        read_only: bool,
    ) -> Result<Option<Box<dyn Send + Sync>>, &'static str> {
        if !self.is_current() {
            return Err("dynamic tool registration is unavailable");
        }
        self.port.acquire_mode_lease(read_only)
    }

    fn prepare_run_mode(&self, read_only: bool) -> Result<(), &'static str> {
        if !self.is_current() {
            return Err("dynamic tool registration is unavailable");
        }
        self.port.prepare_run_mode(read_only)
    }

    fn bind_dispatch_scope(&self, scope: ApprovedScope) -> Option<ApprovedScope> {
        if !self.is_current() {
            return None;
        }
        let bound = self.port.bind_dispatch_scope(scope.clone())?;
        (bound == scope).then_some(bound)
    }

    fn approval_preview(&self, _call: &ToolCall) -> Result<Option<String>, nxa_core::AgentError> {
        // Host policy renders the immutable call view; a dynamic tool cannot
        // supply self-authored approval text.
        Ok(None)
    }

    fn allows_run_approval(&self) -> bool {
        // Reusable approval is host policy, never a tool self-description.
        false
    }

    fn availability(&self) -> ToolAvailability {
        if self.is_current() && self.port.availability() != ToolAvailability::Revoked {
            ToolAvailability::Revocable
        } else {
            ToolAvailability::Revoked
        }
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        if self.availability() == ToolAvailability::Revoked
            || self.backend_state() == BackendState::Unavailable
        {
            return denied("dynamic tool registration is unavailable");
        }
        if call.tool() != self.spec.id() {
            return denied("dynamic tool identity does not match its pinned registration");
        }
        if context.is_cancelled() {
            return static_outcome(
                ExecutionStatus::Cancelled,
                EffectState::NotStarted,
                Evidence::HostObserved,
                "dynamic tool call cancelled before dispatch",
            );
        }
        if context
            .deadline()
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            return static_outcome(
                ExecutionStatus::TimedOut,
                EffectState::NotStarted,
                Evidence::HostObserved,
                "dynamic tool deadline passed before dispatch",
            );
        }
        // No registry lock is held across the invocation.
        if !self.is_current() {
            return denied("dynamic tool registration was withdrawn before dispatch");
        }
        let outcome = self.port.execute(call, context);
        if self.port.availability() == ToolAvailability::Revoked
            || self.port.backend_state() == BackendState::Unavailable
            || context.check_active().is_err()
            || !self.is_current()
        {
            return withheld("dynamic tool changed before result delivery; outcome withheld");
        }
        match outcome.enforce_budget(context.output_budget_bytes()) {
            Ok(outcome) => outcome,
            Err(_) => withheld("dynamic tool output could not be bounded"),
        }
    }

    fn backend_state(&self) -> BackendState {
        if self.is_current() {
            self.port.backend_state()
        } else {
            BackendState::Unavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use nxa_core::{CallId, NormalizedArgs, RunId, TurnId};

    fn owner(principal: &str) -> ToolOwner {
        ToolOwner::new(principal, "install-1", "conn-1", 1).expect("tool owner")
    }

    fn lease(registry: &DynamicToolRegistry, principal: &str) -> ToolLease {
        registry.issue_lease(owner(principal)).expect("lease")
    }

    fn spec(name: &str) -> ToolSpec {
        ToolSpec::new(
            ToolId::new(name, nxa_core::M0_REVISION).expect("tool id"),
            "dynamic tool",
            r#"{"type":"object"}"#,
        )
        .expect("tool spec")
    }

    fn ok_outcome(content: &str) -> ToolOutcome {
        ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            content,
            false,
        )
        .expect("outcome")
    }

    fn call(name: &str) -> ToolCall {
        ToolCall::new(
            RunId::new("run-1").expect("run"),
            TurnId::new("turn-1").expect("turn"),
            CallId::new("call-1").expect("call"),
            ToolId::new(name, nxa_core::M0_REVISION).expect("tool"),
            NormalizedArgs::new("{}").expect("args"),
        )
    }

    fn context(budget: usize) -> ToolContext {
        ToolContext::new(
            budget,
            Duration::ZERO,
            false,
            ApprovedScope::new("tool:test").expect("scope"),
        )
        .expect("context")
    }

    struct TestTool {
        spec: ToolSpec,
        outcome: ToolOutcome,
        calls: Arc<AtomicUsize>,
        run_approval: bool,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    impl TestTool {
        fn new(name: &str) -> Self {
            Self {
                spec: spec(name),
                outcome: ok_outcome("ok"),
                calls: Arc::new(AtomicUsize::new(0)),
                run_approval: false,
                hook: None,
            }
        }

        fn with_outcome(mut self, outcome: ToolOutcome) -> Self {
            self.outcome = outcome;
            self
        }

        fn with_run_approval(mut self, run_approval: bool) -> Self {
            self.run_approval = run_approval;
            self
        }

        fn with_hook(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
            self.hook = Some(Arc::new(hook));
            self
        }
    }

    impl ToolPort for TestTool {
        fn describe(&self) -> ToolSpec {
            self.spec.clone()
        }

        fn allows_run_approval(&self) -> bool {
            self.run_approval
        }

        fn execute(&self, _call: &ToolCall, _context: &ToolContext) -> ToolOutcome {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(hook) = &self.hook {
                hook();
            }
            self.outcome.clone()
        }
    }

    fn registration<'a>(snapshot: &'a DynamicToolSnapshot, name: &str) -> &'a ToolRegistration {
        snapshot
            .registrations()
            .iter()
            .find(|registration| registration.port().describe().id().name() == name)
            .expect("pinned registration")
    }

    #[test]
    fn dynamic_registration_cannot_claim_host_or_plugin_authority() {
        let registry = DynamicToolRegistry::new();
        let lease = lease(&registry, "alice");
        for name in [
            "host_read",
            "host_exec",
            "task",
            "delegate_start",
            "plugin_fixture_echo",
        ] {
            assert_eq!(
                registry.register(&lease, Arc::new(TestTool::new(name)), ToolAccess::Read),
                Err(DynamicToolError::Forbidden)
            );
        }
        assert!(registry.discover(&lease).unwrap().is_empty());
    }

    #[test]
    fn equal_local_ids_do_not_grant_cross_registry_or_sibling_access() {
        let registry = DynamicToolRegistry::new();
        let first = lease(&registry, "alice");
        let foreign = lease(&DynamicToolRegistry::new(), "alice");
        let sibling = lease(&registry, "alice");
        assert!(!registry.revoke_lease(&foreign));
        assert!(registry.snapshot(&foreign).is_err());
        registry
            .register(&first, Arc::new(TestTool::new("alpha")), ToolAccess::Read)
            .unwrap();
        assert_eq!(
            registry.register(
                &sibling,
                Arc::new(TestTool::new("alpha")),
                ToolAccess::Mutation
            ),
            Err(DynamicToolError::Forbidden)
        );
    }

    #[test]
    fn discovery_removal_and_limits_are_bounded_and_lease_scoped() {
        let registry = DynamicToolRegistry::with_limits(1, 2).expect("registry");
        let alice = lease(&registry, "alice");
        let bob = lease(&registry, "bob");
        let first = registry
            .register(&alice, Arc::new(TestTool::new("alpha")), ToolAccess::Read)
            .expect("register");
        assert_eq!(first.access(), ToolAccess::Read);
        assert_eq!(registry.discover(&alice).expect("discover").len(), 1);
        assert!(registry.discover(&bob).expect("discover").is_empty());
        assert_eq!(
            registry.register(&alice, Arc::new(TestTool::new("beta")), ToolAccess::Read,),
            Err(DynamicToolError::Limit)
        );
        assert_eq!(
            registry.register(&bob, Arc::new(TestTool::new("alpha")), ToolAccess::Read,),
            Err(DynamicToolError::Forbidden)
        );
        assert!(!registry.remove(&bob, "alpha").expect("remove scoped"));
        assert!(registry.remove(&alice, "alpha").expect("remove"));
        assert!(registry.discover(&alice).expect("discover").is_empty());
        assert!(
            registry
                .register(
                    &alice,
                    Arc::new(TestTool::new("beta")),
                    ToolAccess::Mutation
                )
                .is_ok()
        );
        let third = registry.issue_lease(owner("carol"));
        assert_eq!(third, Err(DynamicToolError::Limit));
        assert!(registry.revoke_lease(&alice));
        assert!(!registry.revoke_lease(&alice));
        assert!(registry.issue_lease(owner("carol")).is_ok());
    }

    #[test]
    fn same_name_replacement_and_removal_invalidate_pinned_handles() {
        let registry = DynamicToolRegistry::new();
        let lease = lease(&registry, "alice");
        let old_tool = Arc::new(TestTool::new("dynamic"));
        registry
            .register(&lease, old_tool.clone(), ToolAccess::Read)
            .expect("register");
        let snapshot = registry.snapshot(&lease).expect("snapshot");
        let old = registration(&snapshot, "dynamic");
        assert_eq!(old.access(), ToolAccess::Read);
        assert_eq!(
            old.port().execute(&call("dynamic"), &context(64)).status(),
            ExecutionStatus::Succeeded
        );
        assert_eq!(old_tool.calls.load(Ordering::SeqCst), 1);

        let new_tool = Arc::new(TestTool::new("dynamic"));
        let replaced = registry
            .register(&lease, new_tool.clone(), ToolAccess::Mutation)
            .expect("replace");
        assert!(replaced.generation() > snapshot.descriptors()[0].generation());
        assert_eq!(old.port().availability(), ToolAvailability::Revoked);
        let denied = old.port().execute(&call("dynamic"), &context(64));
        assert_eq!(denied.status(), ExecutionStatus::Denied);
        assert_eq!(denied.effect(), EffectState::NotStarted);
        assert_eq!(old_tool.calls.load(Ordering::SeqCst), 1);
        assert_eq!(new_tool.calls.load(Ordering::SeqCst), 0);

        let current = registry.snapshot(&lease).expect("snapshot");
        let current = registration(&current, "dynamic");
        assert_eq!(current.access(), ToolAccess::Mutation);
        assert_eq!(
            current
                .port()
                .execute(&call("dynamic"), &context(64))
                .status(),
            ExecutionStatus::Succeeded
        );
        assert_eq!(new_tool.calls.load(Ordering::SeqCst), 1);
        assert!(registry.remove(&lease, "dynamic").expect("remove"));
        assert_eq!(current.port().availability(), ToolAvailability::Revoked);
        assert_eq!(
            current
                .port()
                .execute(&call("dynamic"), &context(64))
                .status(),
            ExecutionStatus::Denied
        );
    }

    #[test]
    fn lease_and_principal_revocation_isolate_other_principals() {
        let registry = DynamicToolRegistry::with_limits(4, 4).expect("registry");
        let alice = lease(&registry, "alice");
        let bob = lease(&registry, "bob");
        registry
            .register(
                &alice,
                Arc::new(TestTool::new("alice-tool")),
                ToolAccess::Read,
            )
            .expect("alice tool");
        registry
            .register(&bob, Arc::new(TestTool::new("bob-tool")), ToolAccess::Read)
            .expect("bob tool");
        let alice_snapshot = registry.snapshot(&alice).expect("snapshot");
        let bob_snapshot = registry.snapshot(&bob).expect("snapshot");
        let alice_pin = registration(&alice_snapshot, "alice-tool");
        let bob_pin = registration(&bob_snapshot, "bob-tool");

        assert!(registry.revoke_lease(&alice));
        assert_eq!(alice_pin.port().availability(), ToolAvailability::Revoked);
        assert_eq!(
            alice_pin
                .port()
                .execute(&call("alice-tool"), &context(64))
                .status(),
            ExecutionStatus::Denied
        );
        assert_eq!(bob_pin.port().availability(), ToolAvailability::Revocable);
        assert_eq!(
            bob_pin
                .port()
                .execute(&call("bob-tool"), &context(64))
                .status(),
            ExecutionStatus::Succeeded
        );

        assert_eq!(registry.revoke_principal("bob"), 1);
        assert_eq!(bob_pin.port().availability(), ToolAvailability::Revoked);
        assert_eq!(
            bob_pin
                .port()
                .execute(&call("bob-tool"), &context(64))
                .status(),
            ExecutionStatus::Denied
        );
    }

    #[test]
    fn replacement_during_invocation_does_not_hold_lock_and_withholds_result() {
        let registry = DynamicToolRegistry::new();
        let lease = lease(&registry, "alice");
        let registry_for_hook = registry.clone();
        let lease_for_hook = lease.clone();
        let old = Arc::new(
            TestTool::new("mutator")
                .with_outcome(ok_outcome("secret old result"))
                .with_hook(move || {
                    registry_for_hook
                        .register(
                            &lease_for_hook,
                            Arc::new(TestTool::new("mutator")),
                            ToolAccess::Mutation,
                        )
                        .expect("reentrant replacement");
                }),
        );
        registry
            .register(&lease, old.clone(), ToolAccess::Read)
            .expect("register");
        let snapshot = registry.snapshot(&lease).expect("snapshot");
        let pin = registration(&snapshot, "mutator");
        let result = pin.port().execute(&call("mutator"), &context(64));
        assert_eq!(old.calls.load(Ordering::SeqCst), 1);
        assert_eq!(result.status(), ExecutionStatus::Failed);
        assert_eq!(result.effect(), EffectState::Unknown);
        assert_eq!(result.evidence(), Evidence::Uncertain);
        assert!(!result.content().contains("secret old result"));
        assert!(!result.content().contains("ok"));
        assert_eq!(pin.port().availability(), ToolAvailability::Revoked);
    }

    #[test]
    fn self_description_cannot_change_access_or_pinned_descriptor() {
        let registry = DynamicToolRegistry::new();
        let lease = lease(&registry, "alice");
        let claimed = Arc::new(
            TestTool::new("claiming")
                .with_run_approval(true)
                .with_outcome(ok_outcome("ok")),
        );
        let descriptor = registry
            .register(&lease, claimed, ToolAccess::Mutation)
            .expect("register");
        assert_eq!(descriptor.access(), ToolAccess::Mutation);
        let snapshot = registry.snapshot(&lease).expect("snapshot");
        let pinned = registration(&snapshot, "claiming");
        assert_eq!(pinned.access(), ToolAccess::Mutation);
        assert!(!pinned.port().allows_run_approval());
        assert!(
            pinned
                .port()
                .approval_preview(&call("claiming"))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            pinned
                .port()
                .bind_dispatch_scope(ApprovedScope::new("tool:test").expect("scope")),
            Some(ApprovedScope::new("tool:test").expect("scope"))
        );
    }

    #[test]
    fn outputs_are_bounded_and_identity_mismatch_is_denied_without_dispatch() {
        let registry = DynamicToolRegistry::new();
        let lease = lease(&registry, "alice");
        let large = "abcdefghijklmnopqrstuvwxyz0123456789";
        let tool = Arc::new(TestTool::new("large").with_outcome(ok_outcome(large)));
        registry
            .register(&lease, tool.clone(), ToolAccess::Read)
            .expect("register");
        let snapshot = registry.snapshot(&lease).expect("snapshot");
        let pin = registration(&snapshot, "large");
        let bounded = pin.port().execute(&call("large"), &context(16));
        assert_eq!(bounded.status(), ExecutionStatus::Succeeded);
        assert!(bounded.is_truncated());
        assert!(bounded.content().len() <= 16);
        assert_eq!(bounded.content(), &large[..16]);
        assert_eq!(tool.calls.load(Ordering::SeqCst), 1);

        let wrong = pin.port().execute(&call("other"), &context(64));
        assert_eq!(wrong.status(), ExecutionStatus::Denied);
        assert_eq!(wrong.effect(), EffectState::NotStarted);
        assert_eq!(tool.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn owner_validation_is_closed() {
        assert_eq!(
            ToolOwner::new("", "install", "conn", 1),
            Err(DynamicToolError::InvalidOwner)
        );
        assert_eq!(
            ToolOwner::new("alice", "install", "conn", 0),
            Err(DynamicToolError::InvalidOwner)
        );
        assert_eq!(
            ToolOwner::new("bad id", "install", "conn", 1),
            Err(DynamicToolError::InvalidOwner)
        );
        assert!(DynamicToolRegistry::with_limits(0, 1).is_err());
    }
}
