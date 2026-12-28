//! Backend-local container ownership. Only live sessions and their runs pin a workload.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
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

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectMount {
    pub name: String,
    pub root: PathBuf,
    #[serde(default)]
    pub writable: bool,
}

pub(crate) fn validate_projects(
    primary: &Path,
    projects: &[ProjectMount],
) -> Result<(), ContainerError> {
    let home = std::env::var_os("HOME").and_then(|path| std::fs::canonicalize(path).ok());
    let invalid = ContainerError::InvalidWorkspace;
    if primary.canonicalize().as_deref().ok() != Some(primary) {
        return Err(invalid);
    }
    let mut names = std::collections::BTreeSet::new();
    let mut roots = vec![primary];
    for project in projects {
        let name = &project.name;
        let root = &project.root;
        if name.is_empty()
            || name.len() > 32
            || name == "main"
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
            || !root.is_absolute()
            || !root.is_dir()
            || root.canonicalize().as_deref().ok() != Some(root)
            || root
                .to_str()
                .is_none_or(|s| s.contains(',') || s.chars().any(char::is_control))
            || crate::workload::is_protected_workspace(root, home.as_deref())
            || !names.insert(name)
        {
            return Err(invalid);
        }
        roots.push(root);
    }
    // Path ordering groups descendants immediately after their ancestor.
    roots.sort_unstable();
    if roots.windows(2).any(|pair| pair[1].starts_with(pair[0])) {
        return Err(invalid);
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Configuration {
    allocation: ContainerAllocation,
    root: PathBuf,
    projects: Vec<ProjectMount>,
    gateway: String,
    workload: String,
    settings: ToolsSettings,
}

impl Configuration {
    fn project_page(&self, offset: usize, read_only: bool, budget: usize) -> String {
        let mut page = String::new();
        for (i, project) in self.projects.iter().enumerate().skip(offset) {
            let mode = if project.writable && !read_only {
                "rw"
            } else {
                "ro"
            };
            let line = format!("/workspace/{} {mode}\n", project.name);
            let next = format!("next: /workspace/@projects/{i}");
            let reserve = if i + 1 < self.projects.len() {
                next.len() + 1
            } else {
                0
            };
            if i - offset >= self.settings.list_entry_limit
                || page.len() + line.len() + reserve > budget
            {
                page.push_str(if page.is_empty() {
                    "Increase the output budget to list projects."
                } else {
                    &next
                });
                break;
            }
            page.push_str(&line);
        }
        if page.is_empty() {
            page.push_str("No more projects.");
        }
        page
    }

    fn registrations(&self, read_only: bool) -> Result<Vec<ToolRegistration>, ContainerError> {
        validate_projects(&self.root, &self.projects)?;
        crate::workload::registrations(
            &self.root,
            &self.gateway,
            &self.workload,
            &self.settings,
            read_only,
            &self.projects,
        )
    }

    fn same_slot(&self, other: &Self) -> bool {
        self.allocation == other.allocation
            && (self.allocation == ContainerAllocation::Shared || self.root == other.root)
    }
}

#[derive(Default)]
pub struct ContainerManager {
    slots: Mutex<Vec<Entry>>,
    projects: Vec<ProjectMount>,
    primary: Option<PathBuf>,
}

struct Entry {
    slot: Weak<Slot>,
    config: Weak<Configuration>,
}

struct Slot {
    tools: Vec<ToolRegistration>,
    runs: Mutex<Runs>,
    plan_runs: Mutex<Runs>,
    plan: OnceLock<Vec<ToolRegistration>>,
    // Drop last: the slot cannot be upgraded once teardown starts, but the
    // allocation must stay reserved until all tool owners finish cleanup.
    config: Arc<Configuration>,
}

#[derive(Default)]
struct Runs {
    generation: u64,
}

struct RunLease {
    session: Arc<Session>,
    generation: u64,
    read_only: bool,
}

struct Session {
    slot: Arc<Slot>,
    active: Mutex<Weak<RunLease>>,
}

impl ContainerManager {
    /// Explicit startup grants are bound to one primary root.
    pub fn supports_project_selection(&self) -> bool {
        self.primary.is_none()
    }

    /// Parse an operator-owned, immutable list of additional project grants.
    pub fn with_projects(primary: &Path, json: &str) -> Result<Self, ContainerError> {
        let projects: Vec<ProjectMount> =
            serde_json::from_str(json).map_err(|_| ContainerError::InvalidWorkspace)?;
        validate_projects(primary, &projects)?;
        Ok(Self {
            projects,
            primary: Some(primary.to_owned()),
            ..Self::default()
        })
    }

    /// Reports configured extra mounts as names and effective write access.
    /// Host paths stay on the host side.
    pub fn mounts(&self) -> Vec<(&str, bool)> {
        self.projects
            .iter()
            .map(|project| (project.name.as_str(), project.writable))
            .collect()
    }

    /// Attach only to a matching primary workspace and grant set.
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
        if self
            .primary
            .as_ref()
            .is_some_and(|expected| expected != &root)
        {
            return Err(ContainerError::InvalidWorkspace);
        }
        let config = Configuration {
            allocation,
            root,
            projects: self.projects.clone(),
            gateway: gateway.to_owned(),
            workload: workload.to_owned(),
            settings: settings.clone(),
        };
        validate_projects(&config.root, &config.projects)?;
        self.attach(config, |config| config.registrations(false))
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
                    plan_runs: Mutex::default(),
                    plan: OnceLock::new(),
                });
                slots.push(Entry {
                    slot: Arc::downgrade(&slot),
                    config: Arc::downgrade(&slot.config),
                });
                slot
            }
        };
        let session = Arc::new(Session {
            slot,
            active: Mutex::default(),
        });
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
    fn list_projects(
        &self,
        call: &ToolCall,
        context: &ToolContext,
        read_only: bool,
    ) -> Option<ToolOutcome> {
        if call.tool().name() != "host_list" || call.tool() != self.inner().describe().id() {
            return None;
        }
        let args = crate::worker_protocol::parse_unique(call.args().as_str().as_bytes()).ok()?;
        if !crate::worker_protocol::valid_arguments("host_list", &args) {
            return None;
        }
        let path = args.get("path")?.as_str()?;
        let offset = match path {
            "/workspace/@projects" => 0,
            _ => path.strip_prefix("/workspace/@projects/")?.parse().ok()?,
        };
        if let Err(outcome) = crate::file_tools::active_outcome(context) {
            return Some(outcome);
        }
        let budget = context.output_budget_bytes();
        let page = self
            .session
            .slot
            .config
            .project_page(offset, read_only, budget);
        Some(
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownNotApplied,
                Evidence::HostObserved,
                page,
                false,
            )
            .expect("bounded project list")
            .enforce_budget(budget)
            .expect("validated tool budget"),
        )
    }

    fn project_call(&self, call: &ToolCall, read_only: bool) -> Option<ToolCall> {
        let mut args =
            crate::worker_protocol::parse_unique(call.args().as_str().as_bytes()).ok()?;
        crate::worker_protocol::validate_workspace_paths(call.tool().name(), &args).ok()?;
        let path = Path::new(args.get("path")?.as_str()?);
        let main = Path::new("/workspace/main");
        let resolved = if path == Path::new("/workspace") {
            main.to_owned()
        } else {
            main.join(path)
        };
        let mutation = matches!(call.tool().name(), "host_write" | "host_patch");
        if mutation && read_only {
            return None;
        }
        if !resolved.starts_with(main) {
            let name = resolved
                .strip_prefix("/workspace")
                .ok()?
                .iter()
                .next()?
                .to_str()?;
            let grant = self
                .session
                .slot
                .config
                .projects
                .iter()
                .find(|project| project.name == name)?;
            if mutation && !grant.writable {
                return None;
            }
        }
        args["path"] = serde_json::Value::String(resolved.to_str()?.to_owned());
        Some(ToolCall::new(
            call.run().clone(),
            call.turn().clone(),
            call.call().clone(),
            call.tool().clone(),
            nxa_core::NormalizedArgs::new(args.to_string()).ok()?,
        ))
    }

    fn inner(&self) -> &dyn ToolPort {
        self.session.slot.tools[self.index].port().as_ref()
    }

    fn active(&self) -> Option<Arc<RunLease>> {
        self.session.active.lock().ok()?.upgrade()
    }

    fn selected<'a>(&self, lease: &'a RunLease) -> &'a dyn ToolPort {
        let slot = &lease.session.slot;
        let tools = if lease.read_only {
            slot.plan
                .get()
                .expect("Plan prepared before lease publication")
        } else {
            &slot.tools
        };
        tools[self.index].port().as_ref()
    }

    fn scopes(&self, lease: &RunLease) -> Option<(ApprovedScope, ApprovedScope)> {
        let inner = self
            .selected(lease)
            .bind_dispatch_scope(ApprovedScope::new("/workspace").ok()?)?;
        let outer =
            ApprovedScope::new(format!("{}:run:{}", inner.as_str(), lease.generation)).ok()?;
        Some((inner, outer))
    }
}

impl ToolPort for Port {
    fn describe(&self) -> ToolSpec {
        let spec = self.inner().describe();
        let projects = &self.session.slot.config.projects;
        if projects.is_empty() {
            return spec;
        }
        let mut description = spec.description().replace("/workspace", "/workspace/main");
        description.push_str(" Default: /workspace/main. Use host_list on /workspace/@projects to discover additional paths and permissions.");
        ToolSpec::new(spec.id().clone(), description, spec.input_schema_json())
            .expect("fixed built-in project description")
    }

    fn backend_state(&self) -> BackendState {
        match self.active() {
            Some(lease) => self.selected(&lease).backend_state(),
            None => self.inner().backend_state(),
        }
    }

    fn acquire_run_lease(&self) -> Result<Option<Box<dyn Send + Sync>>, &'static str> {
        self.acquire_mode_lease(false)
    }

    fn acquire_mode_lease(
        &self,
        read_only: bool,
    ) -> Result<Option<Box<dyn Send + Sync>>, &'static str> {
        let slot = &self.session.slot;
        let mut session = self
            .session
            .active
            .lock()
            .map_err(|_| "session lock failed")?;
        if session.strong_count() != 0 {
            return Err("session busy");
        }
        let gate = if read_only {
            &slot.plan_runs
        } else {
            &slot.runs
        };
        let mut runs = gate.lock().map_err(|_| "container run lock failed")?;
        slot.check_ready()?;
        if read_only {
            // The Plan gate serializes creation. Never replace Build on failure.
            if slot.plan.get().is_none() {
                let tools = slot.config.registrations(true).map_err(
                    |_| "could not prepare isolated Plan workload; check capacity and mounts",
                )?;
                slot.plan
                    .set(tools)
                    .map_err(|_| "Plan workload already initialized")?;
            }
            if slot
                .plan
                .get()
                .unwrap()
                .iter()
                .any(|tool| tool.port().backend_state() == BackendState::Unavailable)
            {
                return Err("Plan workload unavailable; close attached sessions and reconcile");
            }
        }
        runs.generation = runs
            .generation
            .checked_add(1)
            .ok_or("container run limit")?;
        let lease = Arc::new(RunLease {
            session: self.session.clone(),
            generation: runs.generation,
            read_only,
        });
        *session = Arc::downgrade(&lease);
        Ok(Some(Box::new(lease)))
    }

    fn prepare_run_mode(&self, read_only: bool) -> Result<(), &'static str> {
        let lease = self.active().ok_or("container run lease required")?;
        if lease.read_only != read_only {
            return Err("container run mode does not match lease");
        }
        self.selected(&lease).prepare_run_mode(read_only)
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
            let mapped;
            let call = if !self.session.slot.config.projects.is_empty()
                && call.tool().name() != "host_exec"
            {
                if let Some(page) = self.list_projects(call, context, lease.read_only) {
                    return page;
                }
                let Some(project_call) = self.project_call(call, lease.read_only) else {
                    return ToolOutcome::new(
                        ExecutionStatus::Denied,
                        EffectState::NotStarted,
                        Evidence::HostObserved,
                        "invalid project path or access mode",
                        false,
                    )
                    .expect("static outcome");
                };
                mapped = project_call;
                &mapped
            } else {
                call
            };
            return self
                .selected(&lease)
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
            projects: vec![],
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
            assert!(a.acquire_run_lease().is_err());
            drop(first);
            let next = b.acquire_run_lease().unwrap().unwrap();
            assert_ne!(b.bind_dispatch_scope(scope()).unwrap(), old);
            drop(lease);
            drop(second);
            let slot = manager.slots.lock().unwrap()[0].slot.clone();
            assert!(slot.upgrade().is_some());
            drop(next);
            assert!(slot.upgrade().is_none());
        }
    }

    #[test]
    fn plan_and_build_use_distinct_leases_without_reconfiguring_each_other() {
        let manager = ContainerManager::default();
        let open = || manager.attach(config(Shared, "/a"), create).unwrap();
        let build = open();
        let plan = open();
        let competing = open();
        let slot = manager.slots.lock().unwrap()[0].slot.upgrade().unwrap();
        assert!(slot.plan.set(create(&slot.config).unwrap()).is_ok());
        let build = build[0].port();
        let plan = plan[0].port();
        let _build = build.acquire_mode_lease(false).unwrap().unwrap();
        let _plan = plan.acquire_mode_lease(true).unwrap().unwrap();
        assert!(plan.prepare_run_mode(false).is_err());
        assert!(build.prepare_run_mode(true).is_err());
        assert!(plan.prepare_run_mode(true).is_ok());
        assert!(build.prepare_run_mode(false).is_ok());
        for mode in [false, true] {
            let other = competing[0]
                .port()
                .acquire_mode_lease(mode)
                .unwrap()
                .unwrap();
            assert!(competing[0].port().prepare_run_mode(mode).is_ok());
            assert!(competing[0].port().acquire_mode_lease(!mode).is_err());
            drop(other);
        }
        drop(_plan);
        assert!(competing[0].port().acquire_mode_lease(true).is_ok());
        assert!(competing[0].port().acquire_mode_lease(false).is_ok());
    }

    #[test]
    fn many_grants_are_discoverable_without_disclosing_host_paths() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap();
        let mut cfg = config(Shared, "/unused");
        cfg.root = crates.join("nxa-container");
        for name in [
            "core",
            "config",
            "cli",
            "runtime",
            "tools",
            "bootstrap",
            "headless",
            "tui",
            "server",
            "wire",
        ] {
            cfg.projects.push(ProjectMount {
                name: name.into(),
                root: crates.join(format!("nxa-{name}")),
                writable: true,
            });
        }
        validate_projects(&cfg.root, &cfg.projects).unwrap();
        cfg.settings.list_entry_limit = 2;
        assert_eq!(
            cfg.project_page(0, false, 512),
            "/workspace/core rw\n/workspace/config rw\nnext: /workspace/@projects/2"
        );
        assert_eq!(
            cfg.project_page(8, true, 512),
            "/workspace/server ro\n/workspace/wire ro\n"
        );
        assert!(cfg.project_page(0, false, 54).ends_with("@projects/1"));
        let last = cfg.projects.pop().unwrap();
        for root in [
            cfg.projects[0].root.clone(),
            cfg.projects[0].root.join("src"),
        ] {
            cfg.projects.push(ProjectMount {
                root,
                ..last.clone()
            });
            assert!(validate_projects(&cfg.root, &cfg.projects).is_err());
            cfg.projects.pop();
        }
    }

    #[test]
    fn reject_invalid_project_grants_before_docker() {
        let primary = Path::new(env!("CARGO_MANIFEST_DIR"))
            .canonicalize()
            .unwrap();
        let other = primary.parent().unwrap().join("nxa-core");
        let mount = |name: &str, root: &Path| serde_json::json!({"name": name, "root":root});
        let manager = |items| {
            ContainerManager::with_projects(&primary, &serde_json::Value::Array(items).to_string())
        };
        let valid = mount("core", &other);
        assert!(!manager(vec![valid.clone()]).unwrap().projects[0].writable);
        for bad in [
            mount("main", &other),
            mount("../outside", &other),
            mount("a;id", &other),
            mount("same", &primary),
            mount("nested", &primary.join("src")),
            mount("relative", Path::new("src")),
            mount("system", Path::new("/etc")),
        ] {
            assert!(manager(vec![bad]).is_err());
        }
        assert!(manager(vec![valid.clone(), mount("other", &other)]).is_err());
        assert!(
            manager(vec![
                valid,
                mount("core", &primary.parent().unwrap().join("nxa-tools"))
            ])
            .is_err()
        );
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
        drop(dedicated);

        let base = root.join(format!("multi-{}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        for name in ["primary", "api", "docs"] {
            std::fs::create_dir(base.join(name)).unwrap();
        }
        let primary = base.join("primary");
        let mut grants = serde_json::json!([
            {"name":"api","root":base.join("api"),"writable":true},
            {"name":"docs","root":base.join("docs")}
        ]);
        for i in 0..12 {
            let name = format!("extra{i}");
            let path = base.join(&name);
            std::fs::create_dir(&path).unwrap();
            grants
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"name":name,"root":path}));
        }
        let manager = ContainerManager::with_projects(&primary, &grants.to_string()).unwrap();
        let attach = || {
            manager
                .tools(Shared, &primary, &gateway, &image, &settings)
                .unwrap()
        };
        let build = attach();
        let plan = attach();
        let _build = build[0].port().acquire_mode_lease(false).unwrap().unwrap();
        let _plan = plan[0].port().acquire_mode_lease(true).unwrap().unwrap();
        let invoke = |tools: &[ToolRegistration], name: &str, args: serde_json::Value| {
            let port = tools
                .iter()
                .map(ToolRegistration::port)
                .find(|p| p.describe().id().name() == name)
                .unwrap();
            let scope = port
                .bind_dispatch_scope(ApprovedScope::new("/workspace").unwrap())
                .unwrap();
            let call = ToolCall::new(
                nxa_core::RunId::new("multi").unwrap(),
                nxa_core::TurnId::new("multi").unwrap(),
                nxa_core::CallId::new("multi").unwrap(),
                port.describe().id().clone(),
                nxa_core::NormalizedArgs::new(args.to_string()).unwrap(),
            );
            let timeout = std::time::Duration::from_secs(15);
            let context = ToolContext::new(1024, timeout, false, scope)
                .unwrap()
                .with_control(
                    nxa_core::CancellationToken::new(),
                    std::time::Instant::now() + timeout,
                );
            port.execute(&call, &context)
        };
        // Each command must see both peers before it can finish. Sequential
        // dispatch would time out even if all leases were granted.
        let peers = [attach(), attach()];
        std::thread::scope(|scope| {
            for (index, tools) in [&build, &peers[0], &peers[1]].into_iter().enumerate() {
                scope.spawn(move || {
                    let _lease = (index != 0).then(|| tools[0].port().acquire_run_lease().unwrap().unwrap());
                    let command = format!(": > ready{index}; for i in {{1..100}}; do if [[ -f ready0 && -f ready1 && -f ready2 ]]; then exit 0; fi; sleep 0.05; done; exit 1");
                    let result = invoke(tools, "host_exec", serde_json::json!({"shell_command":command}));
                    assert_eq!(result.status(), ExecutionStatus::Succeeded, "{}", result.content());
                });
            }
        });
        drop(peers);
        let list = serde_json::json!({"path":"/workspace/@projects"});
        let page = invoke(&build, "host_list", list.clone());
        assert!(page.content().contains("/workspace/api rw"));
        assert!(page.content().contains("/workspace/extra11 ro"));
        assert!(!invoke(&plan, "host_list", list).content().contains(" rw"));
        let write = |path| serde_json::json!({"path":path,"content":"ok"});
        for path in ["note", "/workspace/api/note"] {
            let result = invoke(&build, "host_write", write(path));
            assert_eq!(
                result.status(),
                ExecutionStatus::Succeeded,
                "{}",
                result.content()
            );
            assert_eq!(
                invoke(&plan, "host_write", write(path)).status(),
                ExecutionStatus::Denied
            );
            let read = invoke(&plan, "host_read", serde_json::json!({"path":path}));
            assert_eq!(
                read.status(),
                ExecutionStatus::Succeeded,
                "{}",
                read.content()
            );
        }
        for path in [
            "/workspace/docs/note",
            "/workspace/other/note",
            "../docs/note",
        ] {
            assert_eq!(
                invoke(&build, "host_write", write(path)).status(),
                ExecutionStatus::Denied
            );
        }
        let exec = serde_json::json!({"shell_command":"test \"$PWD\" = /workspace/main && test ! -w /workspace/docs && test -f /workspace/api/note"});
        assert_eq!(
            invoke(&plan, "host_exec", exec.clone()).status(),
            ExecutionStatus::Denied
        );
        let result = invoke(&build, "host_exec", exec);
        assert_eq!(
            result.status(),
            ExecutionStatus::Succeeded,
            "{}",
            result.content()
        );
        assert!(primary.join("note").is_file());
        assert!(base.join("api/note").is_file());
        assert!(!base.join("docs/note").exists());
        drop(_plan);
        drop(_build);
        drop(plan);
        drop(build);
        std::fs::remove_dir_all(base).unwrap();
    }
}
