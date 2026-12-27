//! Internal local command ownership. Only the host holds the session lease;
//! retaining a port or an output reader cannot keep the lease alive.
use super::*;
use nxa_core::{CallId, RunId, SessionId, ToolRegistration};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, ExitStatus};
use std::sync::{Arc, Condvar, Mutex};

mod ports;
use ports::Control;
#[cfg(test)]
mod tests;

const ACTIVE: usize = 2;
const RECORDS: usize = 16;
const TAIL: usize = 16 * 1024;
const PAGE: usize = 2048;
const TTL: Duration = Duration::from_secs(300);
const TICK: Duration = Duration::from_millis(10);
static HOST_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static HOST_RECORDS: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicUsize = AtomicUsize::new(1);

type ResultOf<T> = Result<T, &'static str>;

struct Slot(&'static AtomicUsize);

impl Slot {
    fn reserve(counter: &'static AtomicUsize, max: usize) -> ResultOf<Self> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < max).then_some(n + 1)
            })
            .map_err(|_| "task capacity reached")?;
        Ok(Self(counter))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

#[derive(Default)]
struct Tail {
    bytes: VecDeque<u8>,
    end: u64,
}

impl Tail {
    fn append(&mut self, data: &[u8]) {
        self.end += data.len() as u64;
        let data = &data[data.len().saturating_sub(TAIL)..];
        self.bytes
            .drain(..(self.bytes.len() + data.len()).saturating_sub(TAIL));
        self.bytes.extend(data);
    }

    fn page(&self, offset: u64, size: usize) -> ResultOf<Value> {
        if offset > self.end {
            return Err("cursor beyond stream");
        }
        let dropped = self.end - self.bytes.len() as u64;
        let start = offset.max(dropped);
        let data: Vec<u8> = self
            .bytes
            .iter()
            .skip((start - dropped) as usize)
            .take(size)
            .copied()
            .collect();
        Ok(
            json!({"offset":start,"next":start + data.len() as u64,"end":self.end,
            "discarded":dropped,"truncated":offset < dropped,"text":String::from_utf8_lossy(&data)}),
        )
    }
}

#[derive(Default)]
struct State {
    pipes: [Tail; 2],
    stop: bool,
    overdue: bool,
    finished: Option<(Instant, Value)>,
}

struct Task {
    id: String,
    run: RunId,
    call: CallId,
    state: Mutex<State>,
    changed: Condvar,
    _record: Slot,
}

impl Task {
    fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        if state.finished.is_none() {
            state.stop = true;
            self.changed.notify_all();
        }
    }

    fn snapshot(&self, state: &State) -> Value {
        let mut value = match &state.finished {
            Some((_, result)) => result.clone(),
            None if state.overdue => json!({"status":"cleanup_pending"}),
            None if state.stop => json!({"status":"stopping"}),
            None => json!({"status":"running"}),
        };
        value["task_id"] = json!(self.id);
        value["run"] = json!(self.run.as_str());
        value["call"] = json!(self.call.as_str());
        value
    }

    fn wait(&self, until: Instant, observer: Option<&ToolContext>) -> ResultOf<Value> {
        let mut state = self.state.lock().unwrap();
        while state.finished.is_none() {
            if observer.is_some_and(ToolContext::is_cancelled) {
                return Err("wait cancelled");
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || (observer.is_some() && state.overdue) {
                break;
            }
            state = self.changed.wait_timeout(state, left.min(TICK)).unwrap().0;
        }
        Ok(self.snapshot(&state))
    }
}

#[derive(Default)]
struct Registry {
    closed: bool,
    jobs: Vec<Arc<Task>>,
    // Payload eviction must not turn a lost receipt into a second spawn.
    // Once dispatch expires the original context itself rejects any retry.
    admitted: Vec<(RunId, CallId, Instant)>,
}

impl Registry {
    fn prune(&mut self, now: Instant) {
        self.admitted.retain(|(_, _, deadline)| *deadline > now);
        self.jobs.retain(|job| {
            job.state
                .lock()
                .unwrap()
                .finished
                .as_ref()
                .is_none_or(|(at, _)| now.saturating_duration_since(*at) < TTL)
        });
    }
}

struct Local {
    session: SessionId,
    exec: SandboxedExecutor,
    root: (u64, u64),
    registry: Mutex<Registry>,
}

fn identity(path: &Path) -> Option<(u64, u64)> {
    let meta = path.symlink_metadata().ok()?;
    meta.is_dir().then_some((meta.dev(), meta.ino()))
}

/// One non-cloneable lease for a newly authorized live development session.
pub struct SessionTasks(Arc<Local>);

impl SessionTasks {
    pub fn new(
        session: SessionId,
        root: &Path,
        network: bool,
    ) -> Result<Self, nxa_core::AgentError> {
        let exec = SandboxedExecutor::development(root)?.with_network_access(network);
        let root = identity(&exec.root)
            .ok_or_else(|| error(ErrorCategory::InvalidInput, "invalid task root"))?;
        Ok(Self(Arc::new(Local {
            session,
            exec,
            root,
            registry: Mutex::default(),
        })))
    }

    /// Replaces the ordinary development exec registration for this session only.
    pub fn tools(&self) -> [ToolRegistration; 2] {
        [
            ToolRegistration::process(self.0.clone()),
            ToolRegistration::process(Arc::new(Control(self.0.clone()))),
        ]
    }

    /// Revoke admission before stopping jobs. False means cleanup is still owned.
    pub fn close(&self) -> bool {
        let jobs = {
            let mut registry = self.0.registry.lock().unwrap();
            registry.closed = true;
            registry.jobs.clone()
        };
        for job in &jobs {
            job.stop();
        }
        let deadline = Instant::now() + CLEANUP_GRACE;
        for job in &jobs {
            let _ = job.wait(deadline, None);
        }
        let mut registry = self.0.registry.lock().unwrap();
        registry
            .jobs
            .retain(|job| job.state.lock().unwrap().finished.is_none());
        registry.jobs.is_empty()
    }

    /// Prevent idle reclamation during execution and unresolved cleanup.
    pub fn busy(&self) -> bool {
        let mut registry = self.0.registry.lock().unwrap();
        registry.prune(Instant::now());
        registry
            .jobs
            .iter()
            .any(|task| task.state.lock().unwrap().finished.is_none())
    }
}

impl Drop for SessionTasks {
    fn drop(&mut self) {
        self.close();
    }
}

impl Local {
    fn check(&self, call: &ToolCall, context: &ToolContext) -> ResultOf<()> {
        if context.session() != Some(&self.session)
            || context.run() != Some(call.run())
            || context.check_active().is_err()
            || context.deadline().is_none()
            || identity(&self.exec.root) != Some(self.root)
        {
            return Err("inactive task scope");
        }
        Ok(())
    }

    fn start(&self, call: &ToolCall, context: &ToolContext, args: &Value) -> ResultOf<Value> {
        self.check(call, context)?;
        if context.output_budget_bytes() < 64 {
            return Err("task receipt exceeds output budget");
        }
        if context.scope().as_str() != "exec:background"
            || args["background"] != true
            || args.as_object().is_none_or(|obj| obj.len() != 2)
        {
            return Err("background workspace approval required");
        }
        let argv: Vec<_> = args["argv"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("invalid argv")?
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| !s.is_empty() && !s.contains('\0'))
                    .ok_or("invalid argv")
            })
            .collect::<ResultOf<_>>()?;
        if !self.exec.sandbox_available() {
            return Err("sandbox unavailable");
        }
        let mut command = self
            .exec
            .prepare_command(&argv, None, CommandMode::Exec)
            .map_err(|_| "command preparation failed")?
            .command;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // Serialize the final authority check, spawn and publication against close
        // and duplicate calls. The worker never takes the registry lock.
        let mut registry = self.registry.lock().unwrap();
        if registry.closed {
            return Err("session closed");
        }
        self.check(call, context)?;
        registry.prune(Instant::now());
        if let Some(job) = registry
            .jobs
            .iter()
            .find(|job| &job.run == call.run() && &job.call == call.call())
        {
            return Ok(json!({"task_id":job.id,"started":true}));
        }
        if registry
            .admitted
            .iter()
            .any(|(run, id, _)| run == call.run() && id == call.call())
        {
            return Err("task receipt expired");
        }
        if registry.admitted.len() >= 128 {
            return Err("task receipt capacity reached");
        }
        let mut completed = Vec::new();
        for (i, job) in registry.jobs.iter().enumerate() {
            if let Some((at, _)) = job.state.lock().unwrap().finished.as_ref() {
                completed.push((*at, i));
            }
        }
        if registry.jobs.len() - completed.len() >= ACTIVE {
            return Err("session task capacity reached");
        }
        let active = Slot::reserve(&HOST_ACTIVE, 8)?;
        if registry.jobs.len() == RECORDS {
            let (_, index) = completed.into_iter().min().ok_or("task capacity reached")?;
            registry.jobs.swap_remove(index);
        }
        let record = Slot::reserve(&HOST_RECORDS, 128)?;
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| "task ids exhausted")?;
        let job = Arc::new(Task {
            id: format!("t{id:x}"),
            run: call.run().clone(),
            call: call.call().clone(),
            state: Mutex::default(),
            changed: Condvar::new(),
            _record: record,
        });
        let worker = job.clone();
        let origin = context.clone();
        let path = self.exec.root.clone();
        let root = self.root;
        // Reserve the worker before creating any process. A failed spawn closes
        // the sender; a failed handoff returns ownership to the caller.
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        thread::Builder::new()
            .spawn(move || {
                if let Ok(child) = rx.recv() {
                    supervise(child, worker, origin, path, root, active);
                }
            })
            .map_err(|_| "task worker unavailable")?;
        self.check(call, context)?;
        let child = command.spawn().map_err(|_| "sandbox spawn failed")?;
        if let Err(failed) = tx.send(child) {
            let mut child = failed.0;
            terminate_process_group(&mut child);
            retain_process_until_reaped(&mut child);
            return Err("task handoff failed");
        }
        let receipt = json!({"task_id":job.id,"started":true});
        registry.admitted.push((
            job.run.clone(),
            job.call.clone(),
            context.deadline().expect("checked dispatch deadline"),
        ));
        registry.jobs.push(job);
        Ok(receipt)
    }
}

fn supervise(
    mut child: Child,
    job: Arc<Task>,
    origin: ToolContext,
    path: PathBuf,
    root: (u64, u64),
    active: Slot,
) {
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let result = if !both_pipes_nonblocking(set_nonblocking(&stdout), set_nonblocking(&stderr)) {
        abort_unreadable_pipes(&mut child, stdout, stderr);
        json!({"status":"cleanup_failed"})
    } else {
        monitor(
            &mut child,
            [&mut stdout, &mut stderr],
            &job,
            &origin,
            &path,
            root,
        )
    };
    let mut state = job.state.lock().unwrap();
    drop(active);
    state.finished = Some((Instant::now(), result));
    job.changed.notify_all();
}

fn monitor(
    child: &mut Child,
    mut pipes: [&mut dyn Read; 2],
    job: &Task,
    origin: &ToolContext,
    path: &Path,
    root: (u64, u64),
) -> Value {
    let group = rustix::process::Pid::from_child(child);
    let mut buffers = [
        CapturedOutput::new(DRAIN_QUANTUM),
        CapturedOutput::new(DRAIN_QUANTUM),
    ];
    let mut exit: Option<ExitStatus> = None;
    let mut reason = None;
    let mut cleanup = None;
    let mut check_root = Instant::now();
    let mut group_gone = false;
    loop {
        if exit.is_none() {
            match child.try_wait() {
                Ok(status) => exit = status,
                Err(_) => reason = Some("cleanup_failed"),
            }
        }
        let now = Instant::now();
        if exit.is_none() && reason.is_none() {
            if job.state.lock().unwrap().stop || origin.is_cancelled() {
                reason = Some("cancelled");
            } else if origin.check_active().is_err() {
                reason = Some("timed_out");
            } else if now >= check_root {
                check_root = now + Duration::from_millis(100);
                if identity(path) != Some(root) {
                    reason = Some("cancelled");
                }
            }
        }
        if cleanup.is_none() && (reason.is_some() || exit.is_some()) {
            terminate_process_group(child);
            cleanup = Some(now + CLEANUP_GRACE);
        }
        let mut busy = false;
        for (i, buffer) in buffers.iter_mut().enumerate() {
            if buffer.eof {
                continue;
            }
            buffer.bytes.clear();
            if drain_pipe(&mut pipes[i], buffer).is_err() {
                reason = Some("cleanup_failed");
                buffer.eof = true;
            }
            if !buffer.bytes.is_empty() {
                busy = true;
                job.state.lock().unwrap().pipes[i].append(&buffer.bytes);
            }
        }
        if let Some(status) = exit {
            if !group_gone {
                group_gone =
                    rustix::process::test_kill_process_group(group) == Err(rustix::io::Errno::SRCH);
            }
            if group_gone && buffers.iter().all(|b| b.eof) {
                let result = match (reason, status.signal()) {
                    (Some("cleanup_failed"), _) => "cleanup_failed",
                    (Some(cause), Some(9)) => cause,
                    (_, Some(_)) => "signalled",
                    _ => "exited",
                };
                return json!({"status":result,"exit_code":status.code(),"signal":status.signal()});
            }
        }
        if cleanup.is_some_and(|until| now >= until) {
            let mut state = job.state.lock().unwrap();
            state.overdue = true;
            reason = Some("cleanup_failed");
            job.changed.notify_all();
        }
        if !busy {
            thread::sleep(TICK);
        }
    }
}
