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
        let Some(mut child) = self.children.lock().expect("children lock").remove(process) else {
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
