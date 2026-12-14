//! Backend-local container ownership. Only live sessions and their runs pin a workload.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

use nxa_config::ToolsSettings;
use nxa_core::{
    ApprovedScope, BackendState, EffectState, Evidence, ExecutionStatus, ToolCall, ToolContext,
    ToolOutcome, ToolPort, ToolRegistration, ToolSpec,
};

use crate::ContainerError::{self, WorkloadPreparation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerAllocation {
    Shared,
    Dedicated,
}

#[derive(PartialEq, Eq)]
struct Configuration {
    allocation: ContainerAllocation,
    root: PathBuf,
    gateway: String,
    workload: String,
    settings: ToolsSettings,
}

impl Configuration {
    fn same_slot(&self, other: &Self) -> bool {
        self.allocation == other.allocation
            && (self.allocation == ContainerAllocation::Shared || self.root == other.root)
    }
}

#[derive(Default)]
pub struct ContainerManager {
    slots: Mutex<Vec<Entry>>,
}

struct Entry {
    slot: Weak<Slot>,
    config: Weak<Configuration>,
}

struct Slot {
    tools: Vec<ToolRegistration>,
    runs: Mutex<Runs>,
    // Drop last: the slot cannot be upgraded once teardown starts, but the
    // allocation must stay reserved until all tool owners finish cleanup.
    config: Arc<Configuration>,
}

#[derive(Default)]
struct Runs {
    generation: u64,
    active: Weak<RunLease>,
}

struct RunLease {
    session: Arc<Session>,
    generation: u64,
}

struct Session {
    slot: Arc<Slot>,
}

impl ContainerManager {
    /// Attach to a compatible allocation or prepare one. Until multi-mount
    /// support lands, even Shared must reject a different workspace.
    pub fn tools(
        &self,
        allocation: ContainerAllocation,
        workspace: &Path,
        gateway: &str,
        workload: &str,
        settings: &ToolsSettings,
    ) -> Result<Vec<ToolRegistration>, ContainerError> {
        if !workspace.is_absolute() {
            return Err(ContainerError::InvalidWorkspace);
        }
        let root = workspace
            .canonicalize()
            .map_err(|_| ContainerError::InvalidWorkspace)?;
        let config = Configuration {
            allocation,
            root,
            gateway: gateway.to_owned(),
            workload: workload.to_owned(),
            settings: settings.clone(),
        };
        self.attach(config, |config| {
            crate::tool_registrations_with_settings(&config.root, gateway, workload, settings)
        })
    }

    fn attach(
        &self,
        config: Configuration,
        create: impl FnOnce(&Configuration) -> Result<Vec<ToolRegistration>, ContainerError>,
    ) -> Result<Vec<ToolRegistration>, ContainerError> {
        // Serialize first creation so competing sessions cannot both reserve capacity.
        let mut slots = self
            .slots
            .lock()
            .map_err(|_| WorkloadPreparation("allocation lock"))?;
        slots.retain(|entry| entry.config.strong_count() > 0);
        let existing = slots.iter().find(|entry| {
            entry
                .config
                .upgrade()
                .is_some_and(|active| active.same_slot(&config))
        });
        let slot = match existing {
            Some(entry) => {
                let slot = entry
                    .slot
                    .upgrade()
                    .ok_or(WorkloadPreparation("container cleanup in progress"))?;
                if *slot.config != config {
                    return Err(WorkloadPreparation("incompatible container allocation"));
                }
                slot.check_ready().map_err(WorkloadPreparation)?;
                slot
            }
            None => {
                let tools = create(&config)?;
                let slot = Arc::new(Slot {
                    config: Arc::new(config),
                    tools,
                    runs: Mutex::default(),
                });
                slots.push(Entry {
                    slot: Arc::downgrade(&slot),
                    config: Arc::downgrade(&slot.config),
                });
                slot
            }
        };
        let session = Arc::new(Session { slot });
        Ok(session
            .slot
            .tools
            .iter()
            .enumerate()
            .map(|(index, tool)| {
                ToolRegistration::classified(
                    Arc::new(Port {
                        session: session.clone(),
                        index,
                    }),
                    tool.access(),
                )
            })
            .collect())
    }
}

impl Slot {
    fn check_ready(&self) -> Result<(), &'static str> {
        if self
            .tools
            .iter()
            .any(|tool| tool.port().backend_state() == BackendState::Unavailable)
        {
            return Err("container unavailable; close all attached sessions and reconcile");
        }
        Ok(())
    }
}

struct Port {
    session: Arc<Session>,
    index: usize,
}

impl Port {
    fn inner(&self) -> &dyn ToolPort {
        self.session.slot.tools[self.index].port().as_ref()
    }

    fn active(&self) -> Option<Arc<RunLease>> {
        let lease = self.session.slot.runs.lock().ok()?.active.upgrade()?;
        Arc::ptr_eq(&lease.session, &self.session).then_some(lease)
    }

    fn scopes(&self, lease: &RunLease) -> Option<(ApprovedScope, ApprovedScope)> {
        let inner = self
            .inner()
            .bind_dispatch_scope(ApprovedScope::new("/workspace").ok()?)?;
        let outer =
            ApprovedScope::new(format!("{}:run:{}", inner.as_str(), lease.generation)).ok()?;
        Some((inner, outer))
    }
}

impl ToolPort for Port {
    fn describe(&self) -> ToolSpec {
        self.inner().describe()
    }

    fn backend_state(&self) -> BackendState {
        self.inner().backend_state()
    }

    fn acquire_run_lease(&self) -> Result<Option<Box<dyn Send + Sync>>, &'static str> {
        let slot = &self.session.slot;
        let mut runs = slot.runs.lock().map_err(|_| "container run lock failed")?;
        if runs.active.strong_count() != 0 {
            return Err("container busy; retry after the active run finishes");
        }
        slot.check_ready()?;
        runs.generation = runs
            .generation
            .checked_add(1)
            .ok_or("container run limit")?;
        let lease = Arc::new(RunLease {
            session: self.session.clone(),
            generation: runs.generation,
        });
        runs.active = Arc::downgrade(&lease);
        Ok(Some(Box::new(lease)))
    }

    fn prepare_run_mode(&self, read_only: bool) -> Result<(), &'static str> {
        let _lease = self.active().ok_or("container run lease required")?;
        self.inner().prepare_run_mode(read_only)
    }

    fn bind_dispatch_scope(&self, scope: ApprovedScope) -> Option<ApprovedScope> {
        if scope.as_str() != "/workspace" {
            return None;
        }
        let lease = self.active()?;
        self.scopes(&lease).map(|(_, outer)| outer)
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        // A detached blocking call must retain admission even after cancellation.
        if let Some(lease) = self.active()
            && let Some((inner, outer)) = self.scopes(&lease)
            && context.scope() == &outer
        {
            return self
                .inner()
                .execute(call, &context.clone().with_scope(inner));
        }
        ToolOutcome::new(
            ExecutionStatus::Denied,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "container run lease expired",
            false,
        )
        .expect("static outcome")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ContainerAllocation::{Dedicated, Shared};

    fn config(allocation: ContainerAllocation, root: &str) -> Configuration {
        Configuration {
            allocation,
            root: root.into(),
            gateway: "gateway".into(),
            workload: "workload".into(),
            settings: ToolsSettings::default(),
        }
    }

    struct Stub;
    impl ToolPort for Stub {
        fn describe(&self) -> ToolSpec {
            unreachable!()
        }
        fn execute(&self, _: &ToolCall, _: &ToolContext) -> ToolOutcome {
            unreachable!()
        }
    }

    fn create(_: &Configuration) -> Result<Vec<ToolRegistration>, ContainerError> {
        Ok(vec![ToolRegistration::read(Arc::new(Stub))])
    }

    #[test]
    fn incompatible_shared_mount_or_policy_never_reuses_or_replaces_a_live_slot() {
        let manager = ContainerManager::default();
        let _session = manager.attach(config(Shared, "/a"), create).unwrap();
        let mut changed = config(Shared, "/a");
        changed.settings.network_access = !changed.settings.network_access;
        for other in [config(Shared, "/b"), changed] {
            assert!(
                manager
                    .attach(other, |_| panic!("unexpected replacement"))
                    .is_err()
            );
        }
        let _a = manager.attach(config(Dedicated, "/a"), create).unwrap();
        let _b = manager.attach(config(Dedicated, "/b"), create).unwrap();
        assert_eq!(manager.slots.lock().unwrap().len(), 3);
    }

    #[test]
    fn cleanup_must_finish_before_replacement_and_creation_failure_is_retryable() {
        let manager = ContainerManager::default();
        let request = || config(Shared, "/a");
        assert!(
            manager
                .attach(request(), |_| Err(WorkloadPreparation("failed")))
                .is_err()
        );
        let session = manager.attach(request(), create).unwrap();
        let closing = manager.slots.lock().unwrap()[0].config.upgrade().unwrap();
        drop(session);
        assert!(
            manager
                .attach(request(), |_| panic!("cleanup still active"))
                .is_err()
        );
        drop(closing);
        assert!(manager.attach(request(), create).is_ok());
    }

    #[test]
    fn admission_outlives_session_and_rejects_stale_scopes() {
        for mode in [Shared, Dedicated] {
            let manager = ContainerManager::default();
            let first = manager.attach(config(mode, "/a"), create).unwrap();
            let second = manager
                .attach(config(mode, "/a"), |_| panic!("duplicate creation"))
                .unwrap();
            let a = first[0].port();
            let b = second[0].port();
            let scope = || ApprovedScope::new("/workspace").unwrap();
            assert!(a.prepare_run_mode(false).is_err());
            let lease = a.acquire_run_lease().unwrap().unwrap();
            let old = a.bind_dispatch_scope(scope()).unwrap();
            assert!(b.bind_dispatch_scope(scope()).is_none());
            assert!(b.prepare_run_mode(true).is_err());
            drop(first);
            assert!(b.acquire_run_lease().is_err());
            drop(lease);
            let next = b.acquire_run_lease().unwrap().unwrap();
            assert_ne!(b.bind_dispatch_scope(scope()).unwrap(), old);
            drop(second);
            let slot = manager.slots.lock().unwrap()[0].slot.clone();
            assert!(slot.upgrade().is_some());
            drop(next);
            assert!(slot.upgrade().is_none());
        }
    }

    #[test]
    #[ignore = "requires disposable workspace and cached Docker images"]
    fn docker_managed_sessions_reuse_and_release() {
        let manager = ContainerManager::default();
        let root = PathBuf::from(std::env::var_os("NXA_TEST_CONTAINER_WORKSPACE").unwrap());
        let gateway = std::env::var("NXA_TEST_GATEWAY_IMAGE").unwrap();
        let image = std::env::var("NXA_TEST_WORKLOAD_IMAGE").unwrap();
        let settings = ToolsSettings {
            network_access: false,
            ..Default::default()
        };
        let attach = |mode| {
            manager
                .tools(mode, &root, &gateway, &image, &settings)
                .unwrap()
        };
        let first = attach(Shared);
        let second = attach(Shared);
        let dedicated = attach(Dedicated);
        let scope = |tools: &[ToolRegistration]| {
            let port = tools
                .iter()
                .map(ToolRegistration::port)
                .find(|port| port.describe().id().name() == "host_list")
                .unwrap();
            let _run = port.acquire_run_lease().unwrap().unwrap();
            port.prepare_run_mode(false).unwrap();
            let scope = port
                .bind_dispatch_scope(ApprovedScope::new("/workspace").unwrap())
                .unwrap();
            let call = ToolCall::new(
                nxa_core::RunId::new("managed").unwrap(),
                nxa_core::TurnId::new("managed").unwrap(),
                nxa_core::CallId::new("managed").unwrap(),
                port.describe().id().clone(),
                nxa_core::NormalizedArgs::new(r#"{"path":"/workspace"}"#).unwrap(),
            );
            let timeout = std::time::Duration::from_secs(15);
            let context = ToolContext::new(1024, timeout, false, scope.clone())
                .unwrap()
                .with_control(
                    nxa_core::CancellationToken::new(),
                    std::time::Instant::now() + timeout,
                );
            assert_eq!(
                port.execute(&call, &context).status(),
                ExecutionStatus::Succeeded
            );
            scope
        };
        let original = scope(&first);
        drop(first);
        let reused = scope(&second);
        assert_eq!(
            original.as_str().split_once(":run:").unwrap().0,
            reused.as_str().split_once(":run:").unwrap().0
        );
        assert_ne!(original, scope(&dedicated));
        drop(second);
        assert_ne!(original, scope(&attach(Shared)));
    }
}
