//! Feature-gated workload-container lifecycle owner.
//!
//! Keeper health gates tool construction. Runtime authorization is supplied
//! by the explicit container policy; network isolation remains unvalidated.

use std::time::Duration;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};

use nxa_core::{
    ApprovedScope, BackendState, EffectState, Evidence, ExecutionStatus, ToolAccess, ToolCall,
    ToolContext, ToolOutcome, ToolPort, ToolRegistration, ToolSpec,
};

const OWNER_LABEL: &str = "io.nxa.workload-owner";
const RUNNER_OUTPUT_LIMIT: usize = 64 * 1024;
const CREATE_TIMEOUT: Duration = Duration::from_secs(120);
const START_TIMEOUT: Duration = Duration::from_secs(20);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(30);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(5);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
const HEALTH_POLL: Duration = Duration::from_millis(200);
const PROCESS_CLEANUP_GRACE: Duration = Duration::from_millis(250);
static QUARANTINED: OnceLock<Mutex<Vec<QuarantinedEnvironment>>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Unprepared,
    Creating,
    Created,
    Starting,
    ReadinessPending,
    Ready,
    Cleaning,
    Removed,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResultBytes {
    status: Option<i32>,
    stdout: Vec<u8>,
    timed_out: bool,
}

trait Runner: Send + Sync {
    fn run(&self, args: &[String], timeout: Duration, limit: usize) -> Result<ResultBytes, ()>;
}

/// Fixed executable Docker CLI runner. Endpoint selection is default-context
/// only; the only inherited config permitted is the operator's canonical config.
struct DockerRunner {
    executable: PathBuf,
    config: Option<PathBuf>,
    reaper: std::sync::mpsc::Sender<std::process::Child>,
}

impl DockerRunner {
    fn new(executable: &Path, config: Option<&Path>) -> Result<Self, ()> {
        if !executable.is_absolute() || !executable.is_file() {
            return Err(());
        }
        let executable = std::fs::canonicalize(executable).map_err(|_| ())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if executable.metadata().map_err(|_| ())?.permissions().mode() & 0o111 == 0 {
                return Err(());
            }
        }
        let config = config
            .map(std::fs::canonicalize)
            .transpose()
            .map_err(|_| ())?;
        if config.as_ref().is_some_and(|p| !p.is_dir()) {
            return Err(());
        }
        let (reaper, receiver) = std::sync::mpsc::channel::<std::process::Child>();
        std::thread::Builder::new()
            .name("container-cli-reaper".into())
            .spawn(move || {
                while let Ok(mut child) = receiver.recv() {
                    loop {
                        match child.try_wait() {
                            Ok(Some(_)) => break,
                            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                            Err(_) => {
                                let _ = child.kill();
                                let _ = child.wait();
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|_| ())?;
        let runner = Self {
            executable,
            config,
            reaper,
        };
        let probe = runner.run(
            &[
                "context".into(),
                "inspect".into(),
                "default".into(),
                "--format".into(),
                "{{.Endpoints.docker.Host}}".into(),
            ],
            Duration::from_secs(5),
            4096,
        )?;
        let endpoint = String::from_utf8(probe.stdout).map_err(|_| ())?;
        let Some(socket) = endpoint.trim().strip_prefix("unix://") else {
            return Err(());
        };
        if !probe.status.is_some_and(|s| s == 0)
            || probe.timed_out
            || socket.is_empty()
            || !Path::new(socket).is_absolute()
        {
            return Err(());
        }
        Ok(runner)
    }
}

impl Runner for DockerRunner {
    fn run(&self, args: &[String], timeout: Duration, limit: usize) -> Result<ResultBytes, ()> {
        use std::os::fd::AsFd;
        use std::process::{Command, Stdio};
        use std::time::Instant;

        let cap = limit.checked_add(1).ok_or(())?;
        if timeout.is_zero() {
            return Ok(ResultBytes {
                status: None,
                stdout: Vec::new(),
                timed_out: true,
            });
        }
        let deadline = Instant::now().checked_add(timeout).ok_or(())?;
        let mut cmd = Command::new(&self.executable);
        cmd.env_clear()
            .env("DOCKER_CONTEXT", "default")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .args(args);
        if let Some(config) = &self.config {
            cmd.env("DOCKER_CONFIG", config);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd.spawn().map_err(|_| ())?;
        let Some(stdout) = child.stdout.take() else {
            cleanup_child(child, &self.reaper);
            return Err(());
        };
        use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
        if fcntl_getfl(&stdout)
            .and_then(|flags| fcntl_setfl(&stdout, flags | OFlags::NONBLOCK))
            .is_err()
        {
            cleanup_child(child, &self.reaper);
            return Err(());
        }
        let mut output = Vec::with_capacity(cap.min(8192));
        let mut eof = false;
        let mut exit = None;
        let mut failure = false;
        loop {
            if exit.is_none() {
                match child.try_wait() {
                    Ok(status) => exit = status,
                    Err(_) => {
                        failure = true;
                        break;
                    }
                }
            }
            if eof && exit.is_some() {
                break;
            }
            if Instant::now() >= deadline {
                cleanup_child(child, &self.reaper);
                return Ok(ResultBytes {
                    status: None,
                    stdout: output,
                    timed_out: true,
                });
            }
            if !eof {
                let mut buf = [0u8; 8192];
                let amount = cap.saturating_sub(output.len()).min(buf.len());
                match rustix::io::read(stdout.as_fd(), &mut buf[..amount]) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        output.extend_from_slice(&buf[..n]);
                        if output.len() > limit {
                            cleanup_child(child, &self.reaper);
                            return Err(());
                        }
                    }
                    Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => (),
                    Err(_) => {
                        failure = true;
                        break;
                    }
                }
            }
            let timeout = rustix::event::Timespec {
                tv_sec: 0,
                tv_nsec: 10_000_000,
            };
            let mut fds = Vec::new();
            if !eof {
                fds.push(rustix::event::PollFd::new(
                    &stdout,
                    rustix::event::PollFlags::IN,
                ));
            }
            if let Err(error) = rustix::event::poll(&mut fds, Some(&timeout))
                && error != rustix::io::Errno::INTR
            {
                failure = true;
                break;
            }
        }
        if failure {
            cleanup_child(child, &self.reaper);
            return Err(());
        }
        let status = exit.and_then(|s| s.code());
        Ok(ResultBytes {
            status,
            stdout: output,
            timed_out: false,
        })
    }
}

fn cleanup_child(
    mut child: std::process::Child,
    reaper: &std::sync::mpsc::Sender<std::process::Child>,
) {
    #[cfg(unix)]
    if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let deadline = std::time::Instant::now() + Duration::from_millis(250);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => break,
        }
    }
    let _ = reaper.send(child);
}

/// Per-workload Docker limits. The gateway has separate fixed limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkloadLimits {
    pub cpus: u32,
    pub memory_gib: u32,
    pub pids: u32,
}

impl WorkloadLimits {
    pub fn configured() -> Result<Self, &'static str> {
        match std::env::var("NXA_CONTAINER_LIMITS") {
            Ok(value) => Self::parse(&value),
            Err(std::env::VarError::NotPresent) => Self::parse("2:4:256"),
            Err(_) => Err("invalid NXA_CONTAINER_LIMITS"),
        }
    }

    fn parse(value: &str) -> Result<Self, &'static str> {
        let mut fields = value.split(':');
        let mut number = |min: u32, max: u32| {
            fields
                .next()
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|n| (min..=max).contains(n))
                .ok_or("invalid NXA_CONTAINER_LIMITS: expected CPU:GiB:PIDs")
        };
        let limits = Self {
            cpus: number(1, 64)?,
            memory_gib: number(1, 256)?,
            pids: number(32, 4096)?,
        };
        if fields.next().is_some() {
            return Err("unexpected NXA_CONTAINER_LIMITS field");
        }
        Ok(limits)
    }
}

#[derive(Clone)]
pub(crate) struct Config {
    limits: WorkloadLimits,
    workspace: PathBuf,
    projects: Vec<crate::allocation::ProjectMount>,
    resolver_file: PathBuf,
    image: String,
    owner: String,
    name: String,
    gateway_id: String,
    read_only: bool,
    uid: u32,
    gid: u32,
}

impl Config {
    fn new(
        workspace: &Path,
        resolver_file: &Path,
        image: &str,
        nonce: &str,
        gateway_id: &str,
    ) -> Result<Self, ()> {
        let workspace = std::fs::canonicalize(workspace).map_err(|_| ())?;
        if !workspace.is_dir() || !workspace.is_absolute() || workspace.parent().is_none() {
            return Err(());
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .and_then(|p| std::fs::canonicalize(p).ok());
        if is_protected_workspace(&workspace, home.as_deref())
            || !valid_image(image)
            || !valid_nonce(nonce)
            || !valid_id(gateway_id)
            || workspace.to_string_lossy().contains(',')
            || workspace.to_string_lossy().chars().any(char::is_control)
            || !resolver_file.is_absolute()
            || resolver_file.to_string_lossy().contains(',')
            || resolver_file
                .to_string_lossy()
                .chars()
                .any(char::is_control)
        {
            return Err(());
        }
        Ok(Self {
            limits: WorkloadLimits::configured().map_err(|_| ())?,
            workspace,
            projects: Vec::new(),
            resolver_file: resolver_file.to_owned(),
            image: image.to_owned(),
            owner: format!("workload-{nonce}"),
            name: format!("nxa-workload-{nonce}"),
            gateway_id: gateway_id.to_ascii_lowercase(),
            read_only: false,
            uid: 1000,
            gid: 1000,
        })
    }
}

pub(crate) fn is_protected_workspace(workspace: &Path, home: Option<&Path>) -> bool {
    if home.is_some_and(|home| home == workspace || home.starts_with(workspace)) {
        return true;
    }

    let protected = [
        "/etc", "/var", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/dev", "/proc",
        "/sys", "/run", "/root",
    ];
    #[cfg(target_os = "macos")]
    let protected = protected
        .into_iter()
        .chain([
            "/System/Library",
            "/System/Applications",
            "/System/DriverKit",
            "/System/Volumes/Preboot",
            "/System/Volumes/Update",
            "/System/Volumes/iSCPreboot",
            "/Library",
            "/Applications",
            "/private/etc",
            "/private/var",
        ])
        .collect::<Vec<_>>();

    let mut paths: Vec<PathBuf> = protected.into_iter().map(PathBuf::from).collect();
    paths.extend([
        PathBuf::from("/var/lib/docker"),
        PathBuf::from("/var/run/docker"),
        PathBuf::from("/run/docker"),
    ]);
    if let Some(home) = home {
        paths.extend([
            home.join(".docker"),
            home.join(".config/docker"),
            home.join(".local/share/docker"),
            home.join(".local/state/docker"),
        ]);
    }

    paths
        .into_iter()
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .any(|path| workspace.starts_with(&path) || path.starts_with(workspace))
}

struct Workload<R: Runner> {
    runner: R,
    config: Config,
    ownership: Option<Arc<crate::ownership::OwnedRecord>>,
    id: Option<String>,
    state: State,
    cleanup_attempted: bool,
}

impl<R: Runner> Workload<R> {
    #[cfg(test)]
    fn new(runner: R, config: Config) -> Self {
        Self::new_with_ownership(runner, config, None)
    }

    fn new_with_ownership(
        runner: R,
        config: Config,
        ownership: Option<Arc<crate::ownership::OwnedRecord>>,
    ) -> Self {
        Self {
            runner,
            config,
            ownership,
            id: None,
            state: State::Unprepared,
            cleanup_attempted: false,
        }
    }

    fn prepare(&mut self) -> Result<(), ()> {
        if let Some(ownership) = &self.ownership {
            ownership.update(|record| {
                record.workload_name = Some(self.config.name.clone());
                record.resolver_file = Some(self.config.resolver_file.clone());
            })?;
        }
        self.state = State::Creating;
        let args = self.create_args();
        let result = self.runner.run(&args, CREATE_TIMEOUT, RUNNER_OUTPUT_LIMIT);
        match result {
            Ok(r) if r.status == Some(0) && !r.timed_out => {
                let id = String::from_utf8(r.stdout)
                    .ok()
                    .map(|s| s.trim().to_owned());
                if !id.as_deref().is_some_and(valid_id) {
                    self.state = State::Unknown;
                    self.reconcile_create();
                    return Err(());
                }
                let id = id.unwrap();
                self.id = Some(id);
                self.state = State::Created;
                self.persist_workload_id()
            }
            _ => {
                self.state = State::Unknown;
                self.reconcile_create();
                Err(())
            }
        }
    }

    fn persist_workload_id(&self) -> Result<(), ()> {
        if let (Some(ownership), Some(id)) = (&self.ownership, &self.id) {
            ownership.update(|record| record.workload_id = Some(id.clone()))?;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<(), ()> {
        let id = self.id.clone().ok_or(())?;
        self.state = State::Starting;
        let r = self
            .runner
            .run(&["start".into(), id], START_TIMEOUT, RUNNER_OUTPUT_LIMIT);
        match r {
            Ok(v) if v.status == Some(0) && !v.timed_out => {
                self.state = State::ReadinessPending;
                self.wait_until_healthy()
            }
            _ => {
                self.state = State::Unknown;
                let _ = self.close();
                Err(())
            }
        }
    }

    fn wait_until_healthy(&mut self) -> Result<(), ()> {
        let deadline = std::time::Instant::now()
            .checked_add(HEALTH_TIMEOUT)
            .ok_or(())?;
        let id = self.id.clone().ok_or(())?;
        let inspect = vec![
            "inspect".into(),
            "--format".into(),
            format!(
                "{{{{.Id}}}}\t{{{{index .Config.Labels \"{OWNER_LABEL}\"}}}}\t{{{{.State.Running}}}}\t{{{{if .State.Health}}}}{{{{.State.Health.Status}}}}{{{{else}}}}none{{{{end}}}}"
            ),
            id.clone(),
        ];

        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                self.state = State::Unknown;
                let _ = self.close();
                return Err(());
            }
            if let Ok(result) = self.runner.run(
                &inspect,
                remaining.min(INSPECT_TIMEOUT),
                RUNNER_OUTPUT_LIMIT,
            ) && !result.timed_out
                && result.status == Some(0)
            {
                let output = String::from_utf8_lossy(&result.stdout);
                let fields: Vec<_> = output.trim().split('\t').collect();
                if fields.len() == 4 {
                    if fields[0] != id || fields[1] != self.config.owner || fields[2] != "true" {
                        self.state = State::Unknown;
                        let _ = self.close();
                        return Err(());
                    }
                    match fields[3] {
                        "healthy" => {
                            self.state = State::Ready;
                            return Ok(());
                        }
                        "unhealthy" | "none" => {
                            self.state = State::Unknown;
                            let _ = self.close();
                            return Err(());
                        }
                        "starting" => {}
                        _ => {
                            self.state = State::Unknown;
                            let _ = self.close();
                            return Err(());
                        }
                    }
                }
            }
            if std::time::Instant::now() >= deadline {
                self.state = State::Unknown;
                let _ = self.close();
                return Err(());
            }
            std::thread::sleep(
                HEALTH_POLL.min(deadline.saturating_duration_since(std::time::Instant::now())),
            );
        }
    }

    fn probe_shell(&self, id: &str, script: &str) -> Result<(), ()> {
        let args = [
            "exec",
            "--env",
            "BASH_ENV=/dev/null",
            id,
            crate::exec::SHELL_PATH,
            "-c",
            script,
        ]
        .map(str::to_owned);
        let result = self
            .runner
            .run(&args, INSPECT_TIMEOUT, RUNNER_OUTPUT_LIMIT)?;
        if result.status == Some(0) && !result.timed_out {
            Ok(())
        } else {
            Err(())
        }
    }

    fn probe_mount_access(&self, id: &str) -> Result<(), ()> {
        let workspace_check = if self.config.read_only {
            ":"
        } else {
            "test -w ."
        };
        let checks =
            format!("test -r /etc/resolv.conf && test -r . && test -x . && {workspace_check}");
        let mut script = checks.clone();
        for project in &self.config.projects {
            // Bound each Bash argument independently of the number of mounts.
            if script.len() >= 16 * 1024 {
                self.probe_shell(id, &script)?;
                script.clone_from(&checks);
            }
            let path = format!("/workspace/{}", project.name);
            script.push_str(&format!(" && test -r {path} && test -x {path}"));
            if project.writable && !self.config.read_only {
                script.push_str(&format!(" && test -w {path}"));
            }
        }
        self.probe_shell(id, &script)
    }

    fn create_args(&self) -> Vec<String> {
        let Config {
            uid,
            gid,
            read_only,
            ..
        } = self.config;
        let access = if read_only { ",readonly" } else { "" };
        let root = if self.config.projects.is_empty() {
            "/workspace"
        } else {
            "/workspace/main"
        };
        let mut a = vec![
            "create".into(),
            "--pull=never".into(),
            "--name".into(),
            self.config.name.clone(),
            "--label".into(),
            format!("{OWNER_LABEL}={}", self.config.owner),
            "--network".into(),
            format!("container:{}", self.config.gateway_id),
            "--init".into(),
            "--user".into(),
            format!("{uid}:{gid}"),
            "--cap-drop=ALL".into(),
            "--security-opt=no-new-privileges:true".into(),
            "--read-only".into(),
            format!("--pids-limit={}", self.config.limits.pids),
            format!("--memory={}g", self.config.limits.memory_gib),
            format!("--memory-swap={}g", self.config.limits.memory_gib),
            format!("--cpus={}", self.config.limits.cpus),
            "--tmpfs".into(),
            format!("/tmp:rw,noexec,nosuid,nodev,size=512m,uid={uid},gid={gid},mode=0700"),
            "--tmpfs".into(),
            format!("/home/worker:rw,noexec,nosuid,nodev,size=1g,uid={uid},gid={gid},mode=0700"),
            "--mount".into(),
            format!(
                "type=bind,src={},dst={root},bind-propagation=rprivate,bind-recursive=disabled{access}",
                self.config.workspace.display()
            ),
        ];
        for project in &self.config.projects {
            let access = if read_only || !project.writable {
                ",readonly"
            } else {
                ""
            };
            a.extend(["--mount".into(), format!(
                "type=bind,src={},dst=/workspace/{},bind-propagation=rprivate,bind-recursive=disabled{access}",
                project.root.display(), project.name
            )]);
        }
        if !read_only {
            // Build artifacts use Linux tmpfs semantics and stay off the host bind.
            // Plan must not mount writable overlays inside the read-only workspace.
            a.extend([
                "--tmpfs".into(),
                format!(
                    "{root}/node_modules:rw,exec,nosuid,nodev,size=1g,uid={uid},gid={gid},mode=0755"
                ),
                "--tmpfs".into(),
                format!("{root}/.next:rw,nosuid,nodev,size=1g,uid={uid},gid={gid},mode=0755"),
            ]);
        }
        a.extend([
            "--mount".into(),
            format!(
                "type=bind,src={},dst=/etc/resolv.conf,readonly,bind-propagation=rprivate",
                self.config.resolver_file.display()
            ),
            format!("--workdir={root}"),
            "--env=HOME=/home/worker".into(),
            "--env=TMPDIR=/tmp".into(),
            "--entrypoint".into(),
            "/usr/local/bin/nxa-keeper".into(),
            self.config.image.clone(),
            "run".into(),
        ]);
        a
    }

    fn reconcile_create(&mut self) {
        let args = vec![
            "ps".into(),
            "-a".into(),
            "--no-trunc".into(),
            "--filter".into(),
            format!("name=^{}$", self.config.name),
            "--filter".into(),
            format!("label={OWNER_LABEL}={}", self.config.owner),
            "--format".into(),
            "{{.ID}}".into(),
        ];
        if let Ok(r) = self.runner.run(&args, INSPECT_TIMEOUT, RUNNER_OUTPUT_LIMIT)
            && r.status == Some(0)
            && !r.timed_out
        {
            let output = String::from_utf8_lossy(&r.stdout);
            let ids: Vec<_> = output.lines().collect();
            if ids.len() == 1 && valid_id(ids[0]) {
                self.id = Some(ids[0].into());
                self.state = State::Unknown;
                let _ = self.persist_workload_id();
            }
        }
    }

    fn close(&mut self) -> Result<(), ()> {
        if self.state == State::Removed {
            return Ok(());
        }
        if self.cleanup_attempted {
            return Err(());
        }
        self.cleanup_attempted = true;
        let Some(id) = self.id.clone() else {
            return if self.state == State::Unknown {
                Err(())
            } else {
                self.state = State::Removed;
                Ok(())
            };
        };
        self.state = State::Cleaning;
        let deadline = std::time::Instant::now() + CLEANUP_TIMEOUT;
        let inspect = vec![
            "inspect".into(),
            "--format".into(),
            format!("{{{{.Id}}}}\t{{{{index .Config.Labels \"{OWNER_LABEL}\"}}}}"),
            id.clone(),
        ];
        let verified = self
            .run_cleanup(&inspect, deadline, INSPECT_TIMEOUT, RUNNER_OUTPUT_LIMIT)
            .ok()
            .is_some_and(|r| {
                !r.timed_out
                    && r.status == Some(0)
                    && String::from_utf8_lossy(&r.stdout).trim()
                        == format!("{}\t{}", id, self.config.owner)
            });
        if !verified {
            self.state = State::Unknown;
            return Err(());
        }
        let stop = self.run_cleanup(
            &["stop".into(), "--time=1".into(), id.clone()],
            deadline,
            CLEANUP_TIMEOUT,
            RUNNER_OUTPUT_LIMIT,
        );
        if stop.is_err()
            || stop
                .as_ref()
                .is_ok_and(|r| r.timed_out || r.status != Some(0))
        {
            self.state = State::Unknown;
            return Err(());
        }
        let rm = self.run_cleanup(
            &["rm".into(), id],
            deadline,
            CLEANUP_TIMEOUT,
            RUNNER_OUTPUT_LIMIT,
        );
        if rm.is_err()
            || rm.as_ref().is_ok_and(|r| r.timed_out)
            || rm.as_ref().is_ok_and(|r| r.status != Some(0))
        {
            self.state = State::Unknown;
            return Err(());
        }
        self.state = State::Removed;
        self.id = None;
        if let Some(ownership) = &self.ownership
            && ownership
                .update(|record| {
                    record.workload_name = None;
                    record.workload_id = None;
                    record.resolver_file = None;
                })
                .is_err()
        {
            self.state = State::Unknown;
            return Err(());
        }
        Ok(())
    }

    fn run_cleanup(
        &self,
        args: &[String],
        deadline: std::time::Instant,
        operation_limit: Duration,
        output_limit: usize,
    ) -> Result<ResultBytes, ()> {
        let remaining = deadline
            .saturating_duration_since(std::time::Instant::now())
            .saturating_sub(PROCESS_CLEANUP_GRACE);
        if remaining.is_zero() {
            return Ok(ResultBytes {
                status: None,
                stdout: Vec::new(),
                timed_out: true,
            });
        }
        self.runner
            .run(args, remaining.min(operation_limit), output_limit)
    }
}

/// Owns one workload and creates tool adapters only after the keeper passes
/// Docker's bounded health gate.
pub(crate) struct ContainerWorkloadSession {
    read_only: bool,
    dispatch_scope: ApprovedScope,
    workload: Arc<Mutex<Workload<DockerRunner>>>,
    resources: Arc<Mutex<LifecycleResources>>,
    pub(crate) files:
        crate::file_tools::ContainerFileTools<crate::worker_transport::DockerExecTransport>,
    pub(crate) exec: crate::exec::ContainerExecTool<crate::worker_transport::DockerExecTransport>,
}

#[derive(Clone, Copy)]
pub(crate) enum OwnedPortKind {
    Read,
    List,
    Search,
    Write,
    Patch,
    Exec,
}

pub(crate) trait Environment: Sized + Send + Sync + 'static {
    fn open(
        workspace: &Path,
        gateway: &str,
        workload: &str,
        settings: &nxa_config::ToolsSettings,
        read_only: bool,
        projects: &[crate::allocation::ProjectMount],
    ) -> Result<Self, crate::ContainerError>;
    fn read_only(&self) -> bool;
    fn scope(&self) -> &ApprovedScope;
    fn close(&mut self) -> Result<(), ()>;
    fn state(&self, kind: OwnedPortKind) -> BackendState;
    fn invoke(&self, kind: OwnedPortKind, call: &ToolCall, context: &ToolContext) -> ToolOutcome;
}

impl ContainerWorkloadSession {
    fn port(&self, kind: OwnedPortKind) -> &dyn ToolPort {
        match kind {
            OwnedPortKind::Read => &self.files.read,
            OwnedPortKind::List => &self.files.list,
            OwnedPortKind::Search => &self.files.search,
            OwnedPortKind::Write => &self.files.write,
            OwnedPortKind::Patch => &self.files.patch,
            OwnedPortKind::Exec => &self.exec,
        }
    }
}

impl Environment for ContainerWorkloadSession {
    fn open(
        workspace: &Path,
        gateway: &str,
        workload: &str,
        settings: &nxa_config::ToolsSettings,
        read_only: bool,
        projects: &[crate::allocation::ProjectMount],
    ) -> Result<Self, crate::ContainerError> {
        prepare_session(workspace, gateway, workload, settings, read_only, projects)
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn scope(&self) -> &ApprovedScope {
        &self.dispatch_scope
    }
    fn close(&mut self) -> Result<(), ()> {
        self.close()
    }
    fn state(&self, kind: OwnedPortKind) -> BackendState {
        self.port(kind).backend_state()
    }
    fn invoke(&self, kind: OwnedPortKind, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        self.port(kind).execute(call, context)
    }
}

struct OwnedContainerPort<E> {
    owner: Arc<std::sync::RwLock<ContainerOwner<E>>>,
    kind: OwnedPortKind,
    spec: ToolSpec,
}

struct ContainerOwner<E> {
    workspace: PathBuf,
    projects: Vec<crate::allocation::ProjectMount>,
    gateway_image: String,
    workload_image: String,
    settings: nxa_config::ToolsSettings,
    current: Option<E>,
}

impl<E: Environment> ToolPort for OwnedContainerPort<E> {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn prepare_run_mode(&self, read_only: bool) -> Result<(), &'static str> {
        if self
            .owner
            .read()
            .map_err(|_| "container session lock failed")?
            .current
            .as_ref()
            .is_some_and(|current| current.read_only() == read_only)
        {
            return Ok(());
        }
        let mut owner = self
            .owner
            .write()
            .map_err(|_| "container session lock failed")?;
        let current = owner
            .current
            .as_ref()
            .ok_or("container session is unavailable; reopen it")?;
        if current.read_only() == read_only {
            return Ok(());
        }
        let mut previous = owner
            .current
            .take()
            .expect("current environment was checked");
        previous.close().map_err(
            |()| "previous container cleanup is uncertain; reopen the session after reconciliation",
        )?;
        drop(previous);
        owner.current = Some(
            E::open(
                &owner.workspace,
                &owner.gateway_image,
                &owner.workload_image,
                &owner.settings,
                read_only,
                &owner.projects,
            )
            .map_err(|error| match error {
                crate::gateway::ContainerError::WorkloadPreparation(stage) => stage,
                _ => "could not prepare the new container mode; reopen the session",
            })?,
        );
        Ok(())
    }

    fn bind_dispatch_scope(&self, scope: ApprovedScope) -> Option<ApprovedScope> {
        if scope.as_str() != "/workspace" {
            return None;
        }
        Some(self.owner.read().ok()?.current.as_ref()?.scope().clone())
    }

    fn backend_state(&self) -> BackendState {
        let owner = match self.owner.try_read() {
            Ok(owner) => owner,
            Err(std::sync::TryLockError::WouldBlock) => return BackendState::Ready,
            Err(std::sync::TryLockError::Poisoned(_)) => return BackendState::Unavailable,
        };
        let Some(owner) = owner.current.as_ref() else {
            return BackendState::Unavailable;
        };
        owner.state(self.kind)
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        let guard = self.owner.read().ok();
        let session = guard.as_ref().and_then(|owner| owner.current.as_ref());
        let Some(owner) = session.filter(|owner| {
            call.tool() == self.spec.id()
                && context.scope() == owner.scope()
                && (!owner.read_only()
                    || matches!(
                        self.kind,
                        OwnedPortKind::Read | OwnedPortKind::List | OwnedPortKind::Search
                    ))
        }) else {
            return ToolOutcome::new(
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                Evidence::HostObserved,
                "container environment or access mode no longer matches the dispatch",
                false,
            )
            .expect("static outcome");
        };
        let context = &context
            .clone()
            .with_scope(ApprovedScope::new("/workspace").expect("fixed scope"));
        owner.invoke(self.kind, call, context)
    }
}

/// Prepares one gateway/workload pair and returns host-registered container
/// tools. Every port retains the shared owner; dropping the final registration
/// closes the workload before the gateway, or quarantines uncertain resources.
pub fn tool_registrations(
    workspace: &Path,
    gateway_image: &str,
    workload_image: &str,
) -> Result<Vec<ToolRegistration>, crate::gateway::ContainerError> {
    tool_registrations_with_settings(
        workspace,
        gateway_image,
        workload_image,
        &nxa_config::ToolsSettings::default(),
    )
}

/// Prepares container tools with file-tool budgets and a session gateway network policy.
/// Protocol v2 requires rebuilt worker images; older workers fail closed.
pub fn tool_registrations_with_settings(
    workspace: &Path,
    gateway_image: &str,
    workload_image: &str,
    settings: &nxa_config::ToolsSettings,
) -> Result<Vec<ToolRegistration>, crate::gateway::ContainerError> {
    registrations(
        workspace,
        gateway_image,
        workload_image,
        settings,
        false,
        &[],
    )
}

pub(crate) fn registrations(
    workspace: &Path,
    gateway_image: &str,
    workload_image: &str,
    settings: &nxa_config::ToolsSettings,
    read_only: bool,
    projects: &[crate::allocation::ProjectMount],
) -> Result<Vec<ToolRegistration>, crate::gateway::ContainerError> {
    #[cfg(feature = "companion-client")]
    type Selected = crate::companion::remote::Remote;
    #[cfg(not(feature = "companion-client"))]
    type Selected = ContainerWorkloadSession;
    build::<Selected>(
        workspace,
        gateway_image,
        workload_image,
        settings,
        read_only,
        projects,
    )
    .map(|(tools, _)| tools)
}

#[cfg(any(feature = "companion-client", feature = "companion-server"))]
pub(crate) struct Cleanup(Arc<std::sync::RwLock<ContainerOwner<ContainerWorkloadSession>>>);

#[cfg(any(feature = "companion-client", feature = "companion-server"))]
impl Cleanup {
    pub(crate) fn close(self) -> Result<(), ()> {
        self.0
            .write()
            .map_err(|_| ())?
            .current
            .take()
            .ok_or(())?
            .close()
    }
}

#[cfg(any(feature = "companion-client", feature = "companion-server"))]
pub(crate) fn integrated_registrations(
    workspace: &Path,
    gateway: &str,
    workload: &str,
    settings: &nxa_config::ToolsSettings,
    read_only: bool,
    projects: &[crate::allocation::ProjectMount],
) -> Result<(Vec<ToolRegistration>, Cleanup), crate::ContainerError> {
    build::<ContainerWorkloadSession>(workspace, gateway, workload, settings, read_only, projects)
        .map(|(tools, owner)| (tools, Cleanup(owner)))
}

type OwnedTools<E> = (
    Vec<ToolRegistration>,
    Arc<std::sync::RwLock<ContainerOwner<E>>>,
);

fn build<E: Environment>(
    workspace: &Path,
    gateway_image: &str,
    workload_image: &str,
    settings: &nxa_config::ToolsSettings,
    read_only: bool,
    projects: &[crate::allocation::ProjectMount],
) -> Result<OwnedTools<E>, crate::ContainerError> {
    settings
        .validate()
        .map_err(|_| crate::gateway::ContainerError::WorkloadPreparation("tool settings"))?;
    crate::gateway::validate_image_reference(gateway_image)?;
    crate::gateway::validate_image_reference(workload_image)?;
    if !workspace.is_absolute() {
        return Err(crate::gateway::ContainerError::InvalidWorkspace);
    }
    let workspace = std::fs::canonicalize(workspace)
        .map_err(|_| crate::gateway::ContainerError::InvalidWorkspace)?;
    let session = E::open(
        &workspace,
        gateway_image,
        workload_image,
        settings,
        read_only,
        projects,
    )?;
    let [read, list, search, write, patch] = crate::file_tools::specs().map(|(_, spec)| spec);
    let specs = [
        (OwnedPortKind::Read, ToolAccess::Read, read),
        (OwnedPortKind::List, ToolAccess::Read, list),
        (OwnedPortKind::Search, ToolAccess::Read, search),
        (OwnedPortKind::Write, ToolAccess::Mutation, write),
        (OwnedPortKind::Patch, ToolAccess::Mutation, patch),
        (
            OwnedPortKind::Exec,
            ToolAccess::Process,
            crate::exec::spec(settings.network_access),
        ),
    ];
    let owner = Arc::new(std::sync::RwLock::new(ContainerOwner {
        workspace,
        projects: projects.to_vec(),
        gateway_image: gateway_image.to_owned(),
        workload_image: workload_image.to_owned(),
        settings: settings.clone(),
        current: Some(session),
    }));
    let tools = specs
        .into_iter()
        .map(|(kind, access, spec)| {
            let port: Arc<dyn ToolPort + Send + Sync> = Arc::new(OwnedContainerPort {
                owner: Arc::clone(&owner),
                kind,
                spec,
            });
            match access {
                ToolAccess::Read => ToolRegistration::read(port),
                ToolAccess::Mutation => ToolRegistration::mutation(port),
                ToolAccess::Process => ToolRegistration::process(port),
                ToolAccess::Unknown => unreachable!("container built-ins are classified"),
            }
        })
        .collect();
    Ok((tools, owner))
}

fn prepare_session(
    workspace: &Path,
    gateway_image: &str,
    workload_image: &str,
    settings: &nxa_config::ToolsSettings,
    read_only: bool,
    projects: &[crate::allocation::ProjectMount],
) -> Result<ContainerWorkloadSession, crate::gateway::ContainerError> {
    if std::fs::canonicalize(workspace).as_deref().ok() != Some(workspace) {
        return Err(crate::gateway::ContainerError::InvalidWorkspace);
    }
    #[cfg(target_os = "linux")]
    if rustix::process::geteuid().as_raw() == 0 || rustix::process::getegid().as_raw() == 0 {
        return Err(crate::gateway::ContainerError::WorkloadPreparation(
            "use a non-root Linux UID and GID for container execution",
        ));
    }
    let docker = resolve_docker_executable()
        .ok_or(crate::gateway::ContainerError::InvalidDockerExecutable)?;
    let blocked_cidrs = if settings.network_access {
        crate::gateway::discover_host_ipv4_cidrs()?
    } else {
        // No external interface exists in offline mode. Keep the gateway's
        // mandatory CIDR input and local-only readiness policy valid.
        vec!["127.0.0.0/8".to_owned()]
    };
    let gateway = crate::gateway::ContainerEnvironment::prepare_with_network(
        workspace,
        &docker,
        gateway_image,
        &blocked_cidrs,
        settings.network_access,
    )?;
    let nonce = gateway
        .identity()
        .name()
        .strip_prefix("nxa-gw-")
        .ok_or(crate::gateway::ContainerError::DockerFailure)?
        .to_owned();
    ContainerWorkloadSession::prepare(
        gateway,
        workspace,
        workload_image,
        &nonce,
        settings,
        read_only,
        projects,
    )
    .map_err(crate::gateway::ContainerError::WorkloadPreparation)
}

pub(crate) fn resolve_docker_executable() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join("docker");
        let Ok(canonical) = std::fs::canonicalize(candidate) else {
            continue;
        };
        if !canonical.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !canonical
                .metadata()
                .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
            {
                continue;
            }
        }
        return Some(canonical);
    }
    None
}

impl ContainerWorkloadSession {
    pub(crate) fn prepare(
        gateway: crate::gateway::ContainerEnvironment,
        workspace: &Path,
        image: &str,
        nonce: &str,
        settings: &nxa_config::ToolsSettings,
        read_only: bool,
        projects: &[crate::allocation::ProjectMount],
    ) -> Result<Self, &'static str> {
        settings.validate().map_err(|_| "tool settings")?;
        if !gateway.is_healthy() {
            return Err("gateway readiness");
        }
        let gateway_id = gateway.container_id().ok_or("gateway identity")?;
        let resolver_file = ResolverConfigFile::new(nonce).map_err(|_| "resolver file")?;
        let mut config = Config::new(workspace, &resolver_file.path, image, nonce, gateway_id)
            .map_err(|_| "workload configuration")?;
        config.read_only = read_only;
        config.projects = projects.to_vec();
        #[cfg(target_os = "linux")]
        {
            config.uid = rustix::process::geteuid().as_raw();
            config.gid = rustix::process::getegid().as_raw();
        }
        let docker = gateway.docker_executable();
        let trusted_config = gateway.trusted_docker_config();
        let ownership = gateway.ownership_record().ok_or("ownership record")?;
        let runner = DockerRunner::new(docker, trusted_config).map_err(|_| "Docker runner")?;
        let mut workload = Workload::new_with_ownership(runner, config, Some(ownership));
        if workload.prepare().is_err() {
            if workload.close().is_err() {
                retain_quarantined(workload, gateway, resolver_file);
            }
            return Err("workload creation");
        }
        if workload.start().is_err() {
            if workload.state != State::Removed {
                retain_quarantined(workload, gateway, resolver_file);
            }
            return Err("workload readiness");
        }
        let Some(id) = workload.id.as_deref() else {
            if workload.close().is_err() {
                retain_quarantined(workload, gateway, resolver_file);
            }
            return Err("workload identity");
        };
        let transport = workload
            .probe_shell(id, ":")
            .map_err(|()| "workload Bash probe (image must provide /bin/bash)")
            .and_then(|()| {
                workload
                    .probe_mount_access(id)
                    .map_err(|()| "workload UID/GID cannot access the workspace or resolver bind")
            })
            .and_then(|()| {
                crate::worker_transport::DockerExecTransport::new(docker, id, trusted_config)
                    .map(|mut transport| {
                        if !projects.is_empty() {
                            transport.workdir = "/workspace/main";
                        }
                        transport
                    })
                    .map_err(|_| "worker transport")
            })
            .and_then(|transport| {
                let mut client = crate::worker_client::ContainerWorkerClient::new(transport)
                    .with_settings(settings)
                    .expect("settings validated before workload preparation");
                // A fixed read probes the worker without touching workspace metadata.
                let ready = client
                    .execute(
                        "host_list",
                        &serde_json::json!({"path":"/workspace"}),
                        1024,
                        std::time::Instant::now() + INSPECT_TIMEOUT,
                    )
                    .is_ok_and(|outcome| outcome.status() == ExecutionStatus::Succeeded);
                ready
                    .then_some(client)
                    .ok_or("workload worker protocol v2 probe")
            });
        let client = match transport {
            Ok(client) => client,
            Err(stage) => {
                if workload.close().is_err() {
                    retain_quarantined(workload, gateway, resolver_file);
                }
                return Err(stage);
            }
        };
        let workload = Arc::new(Mutex::new(workload));
        let cleanup_workload = Arc::clone(&workload);
        let resources = Arc::new(Mutex::new(LifecycleResources {
            gateway: Some(gateway),
            resolver_file,
        }));
        let cleanup_resources = Arc::clone(&resources);
        let poison_handler: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let mut workload = lock_workload(&cleanup_workload);
            if workload.close().is_err() {
                quarantine_resources(&cleanup_resources);
            }
        });
        let files =
            crate::file_tools::container_file_tools_with_handler(client, Some(poison_handler));
        let exec = files
            .exec_adapter()
            .with_network_access(settings.network_access);
        Ok(Self {
            read_only,
            dispatch_scope: ApprovedScope::new(format!("container:{nonce}:/workspace"))
                .expect("generated environment scope"),
            workload,
            resources,
            files,
            exec,
        })
    }

    pub(crate) fn close(&mut self) -> Result<(), ()> {
        self.files.quarantine();
        if lock_workload(&self.workload).close().is_err() {
            quarantine_resources(&self.resources);
            return Err(());
        }
        let gateway = lock_resources(&self.resources).gateway.take();
        match gateway {
            Some(gateway) => match gateway.close_for_workload() {
                Ok(()) => Ok(()),
                Err(gateway) => {
                    let mut resources = lock_resources(&self.resources);
                    resources.gateway = Some(*gateway);
                    resources.resolver_file.preserve();
                    Err(())
                }
            },
            None => Ok(()),
        }
    }
}

impl Drop for ContainerWorkloadSession {
    fn drop(&mut self) {
        if self.close().is_err() {
            quarantine_resources(&self.resources);
            retain_quarantined_shared(Arc::clone(&self.workload), Arc::clone(&self.resources));
        }
    }
}

fn lock_workload(
    workload: &Mutex<Workload<DockerRunner>>,
) -> MutexGuard<'_, Workload<DockerRunner>> {
    workload
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct LifecycleResources {
    gateway: Option<crate::gateway::ContainerEnvironment>,
    resolver_file: ResolverConfigFile,
}

struct QuarantinedEnvironment {
    _workload: Arc<Mutex<Workload<DockerRunner>>>,
    _resources: Arc<Mutex<LifecycleResources>>,
}

fn retain_quarantined(
    workload: Workload<DockerRunner>,
    mut gateway: crate::gateway::ContainerEnvironment,
    mut resolver_file: ResolverConfigFile,
) {
    gateway.quarantine();
    resolver_file.preserve();
    retain_quarantined_shared(
        Arc::new(Mutex::new(workload)),
        Arc::new(Mutex::new(LifecycleResources {
            gateway: Some(gateway),
            resolver_file,
        })),
    );
}

fn retain_quarantined_shared(
    workload: Arc<Mutex<Workload<DockerRunner>>>,
    resources: Arc<Mutex<LifecycleResources>>,
) {
    QUARANTINED
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(QuarantinedEnvironment {
            _workload: workload,
            _resources: resources,
        });
}

fn lock_resources(resources: &Mutex<LifecycleResources>) -> MutexGuard<'_, LifecycleResources> {
    resources
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn quarantine_resources(resources: &Mutex<LifecycleResources>) {
    let mut resources = lock_resources(resources);
    if let Some(gateway) = resources.gateway.as_mut() {
        gateway.quarantine();
    }
    resources.resolver_file.preserve();
}

struct ResolverConfigFile {
    path: PathBuf,
    preserve: bool,
}

impl ResolverConfigFile {
    fn new(nonce: &str) -> Result<Self, ()> {
        if !valid_nonce(nonce) {
            return Err(());
        }
        let directory = std::fs::canonicalize(std::env::temp_dir()).map_err(|_| ())?;
        let path = directory.join(format!("nxa-resolver-{nonce}"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|_| ())?;
        use std::io::Write;
        if file.write_all(b"nameserver 127.0.0.1\n").is_err() || file.sync_all().is_err() {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(());
        }
        Ok(Self {
            path,
            preserve: false,
        })
    }

    fn preserve(&mut self) {
        self.preserve = true;
    }
}

impl Drop for ResolverConfigFile {
    fn drop(&mut self) {
        if !self.preserve {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl<R: Runner> Drop for Workload<R> {
    fn drop(&mut self) {
        if !self.cleanup_attempted
            && (self.state != State::Unknown || self.id.is_some())
            && self.state != State::Removed
        {
            let _ = self.close();
        }
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_nonce(n: &str) -> bool {
    (16..=64).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_image(image: &str) -> bool {
    crate::gateway::validate_image_reference(image).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_settings_before_images_or_docker_preparation() {
        for settings in [
            nxa_config::ToolsSettings {
                network_access: true,
                permission_mode: None,
                list_entry_limit: 0,
                search_file_bytes: 1,
            },
            nxa_config::ToolsSettings {
                network_access: true,
                permission_mode: None,
                list_entry_limit: 1,
                search_file_bytes: 0,
            },
            nxa_config::ToolsSettings {
                network_access: true,
                permission_mode: None,
                list_entry_limit: nxa_core::LIST_ENTRY_LIMIT + 1,
                search_file_bytes: 1,
            },
            nxa_config::ToolsSettings {
                network_access: true,
                permission_mode: None,
                list_entry_limit: 1,
                search_file_bytes: nxa_core::SEARCH_FILE_BYTES + 1,
            },
        ] {
            let error = tool_registrations_with_settings(
                Path::new("/nonexistent"),
                "invalid",
                "invalid",
                &settings,
            )
            .err()
            .unwrap();
            assert_eq!(
                error,
                crate::ContainerError::WorkloadPreparation("tool settings")
            );
        }
    }

    #[test]
    fn workload_config_accepts_local_image_ids_and_repository_digests() {
        let base = config();
        let nonce = test_nonce();
        for image in [
            format!("sha256:{}", "a".repeat(64)),
            format!("example/workload@sha256:{}", "b".repeat(64)),
        ] {
            let config = Config::new(
                &base.workspace,
                &base.resolver_file,
                &image,
                &nonce,
                &base.gateway_id,
            )
            .expect("workload accepts the same immutable references as the gateway");
            assert_eq!(config.image, image);
        }
        for image in ["example/workload:latest", "sha256:abc", "-bad@sha256:abc"] {
            assert!(
                Config::new(
                    &base.workspace,
                    &base.resolver_file,
                    image,
                    &nonce,
                    &base.gateway_id,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn workload_config_rejects_system_and_docker_control_workspaces() {
        let image = format!("example/workload@sha256:{}", "a".repeat(64));
        let resolver = std::env::temp_dir().join("nxa-resolver-test");
        let id = "f".repeat(64);
        let nonce = test_nonce();

        #[cfg(unix)]
        {
            let system_dir = std::fs::canonicalize("/etc").expect("system config directory");
            assert!(Config::new(&system_dir, &resolver, &image, &nonce, &id).is_err());
        }

        let root = PathBuf::from(std::env::var_os("HOME").expect("test home directory"))
            .join(format!(".nxa-workspace-guard-{}", std::process::id()));
        let home = root.join("home");
        let project = home.join("project");
        let docker = home.join(".docker");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&docker).unwrap();
        let home = std::fs::canonicalize(home).unwrap();
        let project = std::fs::canonicalize(project).unwrap();
        let docker = std::fs::canonicalize(docker).unwrap();

        assert!(is_protected_workspace(&home, Some(&home)));
        assert!(is_protected_workspace(home.parent().unwrap(), Some(&home)));
        assert!(is_protected_workspace(&docker, Some(&home)));
        assert!(!is_protected_workspace(&project, Some(&home)));
        std::fs::remove_dir_all(root).unwrap();
    }

    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    fn test_nonce() -> String {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        format!(
            "{:016x}{:016x}",
            u64::from(std::process::id()),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[cfg(unix)]
    struct FakeDocker(PathBuf);

    #[cfg(unix)]
    impl FakeDocker {
        fn new(script: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "nxa-workload-docker-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let executable = dir.join("docker");
            std::fs::write(&executable, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            Self(executable)
        }

        fn executable(&self) -> &Path {
            &self.0
        }
    }

    #[cfg(unix)]
    impl Drop for FakeDocker {
        fn drop(&mut self) {
            if let Some(parent) = self.0.parent() {
                let _ = std::fs::remove_dir_all(parent);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn docker_runner_uses_default_context_and_preserves_argument_boundaries() {
        let docker = FakeDocker::new(
            "if [ \"$1\" = context ]; then echo unix:///tmp/fake.sock; exit 0; fi\nprintf '%s|%s|' \"$DOCKER_CONTEXT\" \"${DOCKER_HOST-unset}\"\nfor arg in \"$@\"; do printf '<%s>' \"$arg\"; done",
        );
        let runner = DockerRunner::new(docker.executable(), None).unwrap();
        let result = runner
            .run(
                &["argv with spaces".into(), "--literal".into()],
                Duration::from_secs(1),
                128,
            )
            .unwrap();
        assert_eq!(result.status, Some(0));
        assert_eq!(
            result.stdout,
            b"default|unset|<argv with spaces><--literal>"
        );
    }

    #[cfg(unix)]
    #[test]
    fn docker_runner_rejects_remote_context_and_bounds_hang_and_output() {
        let remote = FakeDocker::new("if [ \"$1\" = context ]; then echo tcp://remote; exit 0; fi");
        assert!(DockerRunner::new(remote.executable(), None).is_err());

        let docker = FakeDocker::new(
            "if [ \"$1\" = context ]; then echo unix:///tmp/fake.sock; exit 0; fi\nif [ \"$1\" = hang ]; then exec 1>&-; sleep 5; fi\nhead -c 129 /dev/zero",
        );
        let runner = DockerRunner::new(docker.executable(), None).unwrap();
        let started = std::time::Instant::now();
        let timeout = runner
            .run(&["hang".into()], Duration::from_millis(50), 128)
            .unwrap();
        assert!(timeout.timed_out);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(
            runner
                .run(&["flood".into()], Duration::from_secs(1), 128)
                .is_err()
        );
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<FakeState>>);
    #[derive(Default)]
    struct FakeState {
        calls: Vec<Vec<String>>,
        replies: Vec<ResultBytes>,
    }
    impl Runner for Fake {
        fn run(&self, args: &[String], _: Duration, _: usize) -> Result<ResultBytes, ()> {
            let mut s = self.0.lock().unwrap();
            s.calls.push(args.to_vec());
            if s.replies.is_empty() {
                return Err(());
            }
            Ok(s.replies.remove(0))
        }
    }
    fn ok(out: &str) -> ResultBytes {
        ResultBytes {
            status: Some(0),
            stdout: out.as_bytes().to_vec(),
            timed_out: false,
        }
    }
    fn config() -> Config {
        let path = std::env::current_dir().unwrap();
        let resolver = std::env::temp_dir().join("nxa-resolver-test");
        Config::new(
            &path,
            &resolver,
            &format!("example/workload@sha256:{}", "a".repeat(64)),
            &test_nonce(),
            &"f".repeat(64),
        )
        .unwrap()
    }

    #[test]
    fn workload_limits_require_three_bounded_values() {
        let mut cfg = config();
        cfg.limits = WorkloadLimits::parse("4:8:512").unwrap();
        let argv = Workload::new(Fake::default(), cfg).create_args();
        for flag in [
            "--cpus=4",
            "--memory=8g",
            "--memory-swap=8g",
            "--pids-limit=512",
        ] {
            assert!(argv.iter().any(|arg| arg == flag));
        }
        for invalid in [
            "0:4:256",
            "1:0:32",
            "1:1:4097",
            "2:4",
            "2:4:256:1",
            "65:4:32",
        ] {
            assert!(WorkloadLimits::parse(invalid).is_err());
        }
    }

    #[test]
    fn shell_probe_requires_bash_to_execute_in_the_workload() {
        let fake = Fake::default();
        fake.0.lock().unwrap().replies.extend([
            ok(""),
            ResultBytes {
                status: Some(127),
                ..ok("")
            },
            ResultBytes {
                timed_out: true,
                ..ok("")
            },
        ]);
        let workload = Workload::new(fake.clone(), config());
        let id = "a".repeat(64);
        assert!(workload.probe_shell(&id, ":").is_ok());
        assert!(workload.probe_shell(&id, ":").is_err());
        assert!(workload.probe_shell(&id, ":").is_err());
        assert_eq!(
            fake.0.lock().unwrap().calls[0],
            [
                "exec",
                "--env",
                "BASH_ENV=/dev/null",
                &id,
                "/bin/bash",
                "-c",
                ":"
            ]
        );
    }

    #[test]
    fn plan_mount_is_read_only_and_uses_the_selected_identity() {
        let mut config = config();
        config.read_only = true;
        config.uid = 1234;
        config.gid = 2345;
        let workload = Workload::new(Fake::default(), config);
        let args = workload.create_args();
        assert!(args.windows(2).any(|pair| pair == ["--user", "1234:2345"]));
        assert!(
            args.iter()
                .any(|arg| arg.starts_with("/tmp:") && arg.contains("uid=1234,gid=2345"))
        );
        assert!(
            args.iter()
                .any(|arg| arg.contains("dst=/workspace,") && arg.ends_with(",readonly"))
        );
        assert!(!args.iter().any(|arg| arg.starts_with("/workspace/")));
    }

    #[test]
    #[ignore = "requires local Docker, cached immutable gateway and workload images, and a disposable workspace"]
    fn container_mode_switch_recreates_environment_and_revokes_old_scopes() {
        let workspace = std::env::var_os("NXA_TEST_CONTAINER_WORKSPACE").expect("test workspace");
        let gateway = std::env::var("NXA_TEST_GATEWAY_IMAGE").expect("gateway image");
        let image = std::env::var("NXA_TEST_WORKLOAD_IMAGE").expect("workload image");
        let settings = nxa_config::ToolsSettings {
            network_access: false,
            ..Default::default()
        };
        let registrations =
            tool_registrations_with_settings(Path::new(&workspace), &gateway, &image, &settings)
                .unwrap();
        let list = registrations
            .iter()
            .map(ToolRegistration::port)
            .find(|port| port.describe().id().name() == "host_list")
            .unwrap();
        let request = ToolCall::new(
            nxa_core::RunId::new("mode-test").unwrap(),
            nxa_core::TurnId::new("mode-test").unwrap(),
            nxa_core::CallId::new("mode-test").unwrap(),
            list.describe().id().clone(),
            nxa_core::NormalizedArgs::new(r#"{"path":"/workspace"}"#).unwrap(),
        );
        let list_with = |scope| {
            list.execute(
                &request,
                &ToolContext::new(1024, Duration::from_secs(15), false, scope)
                    .unwrap()
                    .with_control(
                        nxa_core::CancellationToken::new(),
                        std::time::Instant::now() + Duration::from_secs(15),
                    ),
            )
            .status()
        };
        let scope = || {
            list.bind_dispatch_scope(ApprovedScope::new("/workspace").unwrap())
                .unwrap()
        };
        let build = scope();
        list.prepare_run_mode(true).unwrap();
        let plan = scope();
        assert_ne!(build, plan);
        assert_eq!(list_with(build.clone()), ExecutionStatus::Denied);
        assert_eq!(list_with(plan.clone()), ExecutionStatus::Succeeded);
        list.prepare_run_mode(true).unwrap();
        assert_eq!(scope(), plan);
        list.prepare_run_mode(false).unwrap();
        assert_ne!(scope(), plan);
        assert_ne!(scope(), build);

        // Cancel only after the remote command has made an observable change.
        // Neither transport may infer rollback or reuse this workload.
        let exec = registrations
            .iter()
            .map(ToolRegistration::port)
            .find(|port| port.describe().id().name() == "host_exec")
            .unwrap();
        let marker = format!("cancel-started-{}", std::process::id());
        let path = Path::new(&workspace).join(&marker);
        assert!(!path.exists());
        let args =
            serde_json::json!({"shell_command": format!("echo started > {marker}; sleep 30")});
        let call = ToolCall::new(
            request.run().clone(),
            request.turn().clone(),
            nxa_core::CallId::new("cancel-test").unwrap(),
            exec.describe().id().clone(),
            nxa_core::NormalizedArgs::new(args.to_string()).unwrap(),
        );
        let token = nxa_core::CancellationToken::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let context = ToolContext::new(1024, Duration::from_secs(20), false, scope())
            .unwrap()
            .with_control(token.clone(), deadline);
        std::thread::scope(|threads| {
            let result = threads.spawn(|| exec.execute(&call, &context));
            while !path.exists() && !result.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            token.cancel();
            let outcome = result.join().unwrap();
            assert_eq!(std::fs::read_to_string(path).unwrap(), "started\n");
            assert_eq!(outcome.effect(), EffectState::Unknown);
            assert_eq!(outcome.evidence(), Evidence::Uncertain);
            assert_eq!(list.backend_state(), BackendState::Unavailable);
        });
    }

    #[test]
    fn create_argv_uses_fixed_security_and_escaped_mount() {
        let f = Fake::default();
        f.0.lock()
            .unwrap()
            .replies
            .push(ok(&format!("{}\n", "b".repeat(64))));
        let mut w = Workload::new(f.clone(), config());
        w.prepare().unwrap();
        let calls = &f.0.lock().unwrap().calls;
        let a = &calls[0];
        assert!(a.contains(&"--cap-drop=ALL".into()));
        assert!(a.contains(&"--read-only".into()));
        assert!(a.contains(&"--init".into()));
        assert!(a.contains(&"--memory-swap=4g".into()));
        assert!(a.contains(&"/usr/local/bin/nxa-keeper".into()));
        assert!(!a.iter().any(|arg| arg.starts_with("--env=PATH=")));
        assert!(!a.iter().any(|arg| arg.starts_with("--env=LC_ALL=")));
        assert!(a.iter().any(|arg| {
            arg == "/workspace/node_modules:rw,exec,nosuid,nodev,size=1g,uid=1000,gid=1000,mode=0755"
        }));
        assert!(a.iter().any(|arg| {
            arg == "/workspace/.next:rw,nosuid,nodev,size=1g,uid=1000,gid=1000,mode=0755"
        }));
        assert_eq!(
            &a[a.len() - 4..],
            &[
                "--entrypoint",
                "/usr/local/bin/nxa-keeper",
                &w.config.image,
                "run"
            ]
        );
        assert!(a.contains(&format!("container:{}", "f".repeat(64))));
        assert!(a.iter().any(|x| x.starts_with("type=bind,src=")
            && x.ends_with(",dst=/workspace,bind-propagation=rprivate,bind-recursive=disabled")));
        assert!(
            a.iter()
                .any(|x| x.contains("dst=/etc/resolv.conf,readonly"))
        );
        assert_eq!(w.state, State::Created);
        w.id = None;
        w.state = State::Removed;
    }

    #[test]
    fn resolver_file_is_private_and_removed_when_owner_drops() {
        let nonce = test_nonce();
        let resolver = ResolverConfigFile::new(&nonce).unwrap();
        assert_eq!(
            std::fs::read(&resolver.path).unwrap(),
            b"nameserver 127.0.0.1\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&resolver.path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let path = resolver.path.clone();
        drop(resolver);
        assert!(!path.exists());
    }

    #[test]
    fn start_failure_cleans_up_in_verified_order() {
        let f = Fake::default();
        let id = "a".repeat(64);
        let config = config();
        let owner = config.owner.clone();
        f.0.lock().unwrap().replies.extend([
            ok(&format!("{id}\n")),
            ResultBytes {
                status: Some(1),
                stdout: vec![],
                timed_out: false,
            },
            ok(&format!("{id}\t{owner}\n")),
            ok(""),
            ok(""),
        ]);
        let mut w = Workload::new(f.clone(), config);
        w.prepare().unwrap();
        assert!(w.start().is_err());
        let calls = &f.0.lock().unwrap().calls;
        assert_eq!(
            calls.iter().map(|c| c[0].as_str()).collect::<Vec<_>>(),
            ["create", "start", "inspect", "stop", "rm"]
        );
        w.state = State::Removed;
    }

    #[test]
    fn inspect_error_never_removes_and_remove_timeout_is_not_retried_on_drop() {
        let f = Fake::default();
        let id = "a".repeat(64);
        f.0.lock().unwrap().replies.extend([
            ok(&format!("{id}\n")),
            ResultBytes {
                status: None,
                stdout: vec![],
                timed_out: true,
            },
        ]);
        let mut w = Workload::new(f.clone(), config());
        w.prepare().unwrap();
        assert!(w.close().is_err());
        assert_eq!(
            f.0.lock()
                .unwrap()
                .calls
                .iter()
                .map(|c| c[0].as_str())
                .collect::<Vec<_>>(),
            ["create", "inspect"]
        );
        w.state = State::Removed;

        let f = Fake::default();
        let config = config();
        let owner = config.owner.clone();
        f.0.lock().unwrap().replies.extend([
            ok(&format!("{id}\n")),
            ok(&format!("{id}\t{owner}\n")),
            ok(""),
            ResultBytes {
                status: None,
                stdout: vec![],
                timed_out: true,
            },
        ]);
        let mut w = Workload::new(f.clone(), config);
        w.prepare().unwrap();
        assert!(w.close().is_err());
        assert_eq!(w.state, State::Unknown);
        let before_drop = f.0.lock().unwrap().calls.len();
        drop(w);
        assert_eq!(f.0.lock().unwrap().calls.len(), before_drop);
    }

    #[test]
    fn malformed_create_output_reconciles_and_workspace_comma_is_rejected() {
        let f = Fake::default();
        let id = "b".repeat(64);
        f.0.lock()
            .unwrap()
            .replies
            .extend([ok("not-an-id\n"), ok(&format!("{id}\n"))]);
        let mut w = Workload::new(f.clone(), config());
        assert!(w.prepare().is_err());
        assert_eq!(w.id.as_deref(), Some(id.as_str()));
        assert_eq!(f.0.lock().unwrap().calls[1][0], "ps");
        w.state = State::Removed;

        let dir = std::env::temp_dir().join(format!("nxa,workload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            Config::new(
                &dir,
                &std::env::temp_dir().join("nxa-resolver-test"),
                &format!("example/workload@sha256:{}", "a".repeat(64)),
                &test_nonce(),
                &"f".repeat(64)
            )
            .is_err()
        );
        std::fs::remove_dir(&dir).unwrap();
    }
    #[test]
    fn create_timeout_reconciles_exact_name_and_label() {
        let f = Fake::default();
        let config = config();
        let owner = config.owner.clone();
        let mut s = f.0.lock().unwrap();
        s.replies.extend([
            ResultBytes {
                status: None,
                stdout: vec![],
                timed_out: true,
            },
            ok(&format!("{}\n", "c".repeat(64))),
            ok(&format!("{}\t{owner}\n", "c".repeat(64))),
            ok(""),
            ok(""),
        ]);
        drop(s);
        let mut w = Workload::new(f.clone(), config);
        assert!(w.prepare().is_err());
        assert_eq!(
            w.id.as_deref(),
            Some("cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc")
        );
        assert_eq!(w.state, State::Unknown);
        assert!(
            f.0.lock().unwrap().calls[1]
                .iter()
                .any(|x| x == &format!("label={OWNER_LABEL}={owner}"))
        );
        assert!(
            f.0.lock().unwrap().calls[1]
                .iter()
                .any(|x| x == "--no-trunc")
        );
        drop(w);
        assert_eq!(
            f.0.lock()
                .unwrap()
                .calls
                .iter()
                .map(|call| call[0].as_str())
                .collect::<Vec<_>>(),
            ["create", "ps", "inspect", "stop", "rm"]
        );
    }
    #[test]
    fn readiness_is_not_healthy_and_close_verifies_owner() {
        let f = Fake::default();
        let config = config();
        let owner = config.owner.clone();
        let mut s = f.0.lock().unwrap();
        let id = "d".repeat(64);
        s.replies.extend([
            ok(&format!("{id}\n")),
            ok("started\n"),
            ok(&format!("{id}\t{owner}\ttrue\tstarting\n")),
            ok(&format!("{id}\t{owner}\ttrue\thealthy\n")),
            ok(&format!("{id}\t{owner}\n")),
            ok("stopped\n"),
            ok(""),
        ]);
        drop(s);
        let mut w = Workload::new(f.clone(), config);
        w.prepare().unwrap();
        w.start().unwrap();
        assert_eq!(w.state, State::Ready);
        w.close().unwrap();
        assert_eq!(w.state, State::Removed);
        w.close().unwrap();
        assert_eq!(f.0.lock().unwrap().calls[2][0], "inspect");
    }

    #[test]
    fn unhealthy_keeper_is_cleaned_and_never_becomes_ready() {
        let f = Fake::default();
        let id = "d".repeat(64);
        let config = config();
        let owner = config.owner.clone();
        f.0.lock().unwrap().replies.extend([
            ok(&format!("{id}\n")),
            ok("started\n"),
            ok(&format!("{id}\t{owner}\ttrue\tunhealthy\n")),
            ok(&format!("{id}\t{owner}\n")),
            ok("stopped\n"),
            ok(""),
        ]);
        let mut w = Workload::new(f.clone(), config);
        w.prepare().unwrap();
        assert!(w.start().is_err());
        assert_eq!(w.state, State::Removed);
        assert_eq!(
            f.0.lock()
                .unwrap()
                .calls
                .iter()
                .map(|call| call[0].as_str())
                .collect::<Vec<_>>(),
            ["create", "start", "inspect", "inspect", "stop", "rm"]
        );
    }
    #[test]
    fn foreign_resource_is_never_removed() {
        let f = Fake::default();
        let mut s = f.0.lock().unwrap();
        s.replies.extend([
            ok(&format!("{}\n", "e".repeat(64))),
            ok("different\towner\n"),
        ]);
        drop(s);
        let mut w = Workload::new(f.clone(), config());
        w.prepare().unwrap();
        assert!(w.close().is_err());
        assert_eq!(w.state, State::Unknown);
        assert_eq!(f.0.lock().unwrap().calls.len(), 2);
        w.id = None;
        w.state = State::Removed;
    }
}
