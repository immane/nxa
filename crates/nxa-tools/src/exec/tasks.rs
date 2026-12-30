//! Internal local command ownership. Only the host holds the session lease;
//! retaining a port or an output reader cannot keep the lease alive.
use super::*;
use nxa_core::provider::{ChildCompletion, ChildStatus};
use nxa_core::{CallId, RunId, SessionId, ToolRegistration};
use nxa_schedule::command::{self, Commands, Delivery, Notice, Phase};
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

const TAIL: usize = 16 * 1024;
const PAGE: usize = 2048;
// Worst-case JSON framing for a page at u64::MAX stream cursors. Text is
// bounded below assuming every raw byte escapes as a six-byte sequence.
const PAGE_OVERHEAD: usize = 147;
const PAGE_ESCAPE_BYTES: usize = 6;
const MIN_OUTPUT_BUDGET: usize = PAGE_OVERHEAD + PAGE_ESCAPE_BYTES;
const TICK: Duration = Duration::from_millis(10);
static HOST_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static HOST_RECORDS: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicUsize = AtomicUsize::new(1);

type ResultOf<T> = Result<T, &'static str>;

/// Typed host-only refusal for transferring a live foreground command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferError {
    WrongSession,
    SessionClosed,
    InactiveScope,
    UnknownForeground,
    NotRunning,
    ReceiptExpired,
    ReceiptCapacity,
    Capacity,
    IdExhausted,
}

impl TransferError {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WrongSession => "wrong session",
            Self::SessionClosed => "session closed",
            Self::InactiveScope => "inactive task scope",
            Self::UnknownForeground => "no matching foreground command",
            Self::NotRunning => "foreground command is no longer transferable",
            Self::ReceiptExpired => "task receipt expired",
            Self::ReceiptCapacity => "task receipt capacity reached",
            Self::Capacity => "task capacity reached",
            Self::IdExhausted => "task ids exhausted",
        }
    }
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::error::Error for TransferError {}

fn output_page_size(budget: usize) -> usize {
    PAGE.min(budget.saturating_sub(PAGE_OVERHEAD) / PAGE_ESCAPE_BYTES)
}

/// Budget needed for the receipt, every terminal snapshot shape, and a
/// non-empty output page for this call's identities at the maximum task ID.
fn minimum_task_budget(run: &RunId, call: &CallId) -> usize {
    // IDs are JSON-safe ASCII. The task suffix is hexadecimal; Unix exit
    // codes and signals fit within the four bytes reserved by each null.
    const FRAME: &str = r#"{"task_id":"t","run":"","call":"","status":"cleanup_failed","exit_code":null,"signal":null}"#;
    let terminal =
        FRAME.len() + usize::BITS as usize / 4 + run.as_str().len() + call.as_str().len();
    terminal.max(MIN_OUTPUT_BUDGET)
}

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
        let skip = (start - dropped) as usize;
        let available = self.bytes.len() - skip;
        let scan = available.min(size.saturating_add(3));
        let data: Vec<u8> = self.bytes.iter().skip(skip).take(scan).copied().collect();
        let consumed = page_prefix(&data, size);
        Ok(
            json!({"offset":start,"next":start + consumed as u64,"end":self.end,
            "discarded":dropped,"truncated":offset < dropped,
            "text":String::from_utf8_lossy(&data[..consumed])}),
        )
    }
}

/// Count raw bytes for one page without splitting a valid UTF-8 encoding.
/// The first decoded unit may cross the nominal byte size at very low budgets;
/// invalid sequences are consumed as bounded replacement units so offsets
/// always advance.
fn page_prefix(data: &[u8], size: usize) -> usize {
    let mut used = 0;
    for chunk in data.utf8_chunks() {
        let valid = chunk.valid();
        if used + valid.len() > size {
            let end = used + valid.floor_char_boundary(size - used);
            return if end == 0 {
                valid.ceil_char_boundary(size)
            } else {
                end
            };
        }
        used += valid.len();
        if used != 0 && used + chunk.invalid().len() > size {
            break;
        }
        used += chunk.invalid().len();
        if used >= size {
            break;
        }
    }
    used
}

#[derive(Default)]
struct State {
    pipes: [Tail; 2],
    phase: Phase<Value>,
    foreground: Option<Result<(String, bool), Failure>>,
    transferred: Option<String>,
    exit_observed: bool,
    background: bool,
    active: Option<Slot>,
}

struct Task {
    id: String,
    run: RunId,
    call: CallId,
    notification: Option<(Arc<Commands>, Arc<Notice>)>,
    state: Arc<Mutex<State>>,
    changed: Arc<Condvar>,
    _record: Slot,
}

struct Foreground {
    run: RunId,
    call: CallId,
    origin: ToolContext,
    state: Arc<Mutex<State>>,
    changed: Arc<Condvar>,
}

impl Foreground {
    fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        state.phase.stop();
        self.changed.notify_all();
    }

    fn active(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.phase.finished_at().is_none() && state.transferred.is_none()
    }
}

impl Task {
    fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        if state.phase.finished_at().is_none()
            && let Some((_, notice)) = &self.notification
        {
            notice.collect();
        }
        state.phase.stop();
        self.changed.notify_all();
    }

    fn snapshot(&self, state: &State) -> Value {
        let mut value = match &state.phase {
            Phase::Finished(_, result) => result.clone(),
            Phase::CleanupPending => json!({"status":"cleanup_pending"}),
            Phase::Stopping => json!({"status":"stopping"}),
            Phase::Running => json!({"status":"running"}),
        };
        value["task_id"] = json!(self.id);
        value["run"] = json!(self.run.as_str());
        value["call"] = json!(self.call.as_str());
        value
    }

    fn wait(&self, until: Instant, observer: Option<&ToolContext>) -> ResultOf<Value> {
        let mut state = self.state.lock().unwrap();
        while state.phase.finished_at().is_none() {
            if observer.is_some_and(ToolContext::is_cancelled) {
                return Err("wait cancelled");
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero()
                || (observer.is_some() && matches!(state.phase, Phase::CleanupPending))
            {
                break;
            }
            state = self.changed.wait_timeout(state, left.min(TICK)).unwrap().0;
        }
        let snapshot = self.snapshot(&state);
        if let Some(ctx) = observer
            && state.phase.finished_at().is_some()
            && let Some((_, notice)) = &self.notification
            && !ctx.is_cancelled()
            && snapshot.to_string().len() <= ctx.output_budget_bytes()
        {
            notice.collect();
        }
        Ok(snapshot)
    }
}

fn stop_snapshot(job: &Task) -> Value {
    job.stop();
    job.snapshot(&job.state.lock().unwrap())
}

fn output_page(job: &Task, stream: Option<&str>, offset: u64, size: usize) -> ResultOf<Value> {
    let index = match stream {
        Some("stdout") | None => 0,
        Some("stderr") => 1,
        _ => return Err("invalid stream"),
    };
    if size == 0 {
        return Err("output budget too small");
    }
    job.state.lock().unwrap().pipes[index].page(offset, size)
}

#[derive(Default)]
struct Registry {
    closed: bool,
    jobs: Vec<Arc<Task>>,
    foreground: Vec<Arc<Foreground>>,
    // Payload eviction must not turn a lost receipt into a second spawn.
    // Once dispatch expires the original context itself rejects any retry.
    admitted: Vec<(RunId, CallId, Instant)>,
}

impl Registry {
    fn prune(&mut self, now: Instant) {
        self.admitted.retain(|(_, _, deadline)| *deadline > now);
        self.jobs
            .retain(|job| !job.state.lock().unwrap().phase.expired(now));
        self.foreground.retain(|entry| {
            let state = entry.state.lock().unwrap();
            state.phase.finished_at().is_none() && state.transferred.is_none()
        });
    }

    fn list(&mut self) -> Value {
        self.prune(Instant::now());
        Value::Array(
            self.jobs
                .iter()
                .map(|job| job.snapshot(&job.state.lock().unwrap()))
                .collect(),
        )
    }

    fn find(&mut self, id: &str) -> ResultOf<Arc<Task>> {
        self.prune(Instant::now());
        self.jobs
            .iter()
            .find(|job| job.id == id)
            .cloned()
            .ok_or("unknown or expired task")
    }
}

struct Local {
    session: SessionId,
    exec: SandboxedExecutor,
    authority: Arc<Authority>,
    registry: Mutex<Registry>,
    schedule: Option<Arc<Commands>>,
}

struct Authority {
    path: PathBuf,
    root: (u64, u64),
    authorized: Box<dyn Fn() -> bool + Send + Sync>,
    revoked: std::sync::atomic::AtomicBool,
}

impl Authority {
    fn live(&self) -> bool {
        if self.revoked.load(Ordering::Acquire) {
            return false;
        }
        if identity(&self.path) != Some(self.root) || !(self.authorized)() {
            // A restored catalog entry cannot revive a revoked lease.
            self.revoked.store(true, Ordering::Release);
            return false;
        }
        !self.revoked.load(Ordering::Acquire)
    }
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
        let authority = Arc::new(Authority {
            path: exec.root.clone(),
            root,
            authorized: Box::new(|| true),
            revoked: Default::default(),
        });
        Ok(Self(Arc::new(Local {
            session,
            exec,
            authority,
            registry: Mutex::default(),
            schedule: None,
        })))
    }

    /// Bind the host's live project grant before publishing any ports.
    pub fn with_authorization(mut self, check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let local = Arc::get_mut(&mut self.0).expect("unregistered tools");
        Arc::get_mut(&mut local.authority)
            .expect("no workers")
            .authorized = Box::new(check);
        self
    }

    pub fn authorized(&self) -> bool {
        self.0.authority.live()
    }

    /// Install before registration, only for a negotiated model and client.
    pub fn with_delivery(mut self) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("unregistered tools")
            .schedule = Some(Arc::default());
        self
    }

    pub fn schedule(&self) -> Option<&Arc<Commands>> {
        self.0.schedule.as_ref()
    }

    /// Host-side task controls shared with the model-facing task tool.
    pub fn inspect(
        &self,
        action: &str,
        task_id: Option<&str>,
        stream: Option<&str>,
        offset: u64,
    ) -> Result<serde_json::Value, &'static str> {
        self.0.inspect(action, task_id, stream, offset)
    }

    /// Replaces the ordinary development exec registration for this session only.
    pub fn tools(&self) -> [ToolRegistration; 2] {
        [
            ToolRegistration::process(self.0.clone()),
            ToolRegistration::process(Arc::new(Control(self.0.clone()))),
        ]
    }

    /// Host-only transfer of one exact live foreground call to an explicit
    /// background task. The trusted caller supplies the live workspace lease;
    /// no model-facing tool calls this method. Success and call-identity
    /// retries return the same start receipt; other outcomes return a typed
    /// refusal and leave the command in the foreground.
    pub fn transfer_foreground(
        &self,
        session: &SessionId,
        run: &RunId,
        call: &CallId,
    ) -> Result<serde_json::Value, TransferError> {
        if session != &self.0.session {
            return Err(TransferError::WrongSession);
        }
        let mut registry = self.0.registry.lock().unwrap();
        if registry.closed {
            return Err(TransferError::SessionClosed);
        }
        if !self.0.authority.live() {
            return Err(TransferError::InactiveScope);
        }
        let now = Instant::now();
        registry.prune(now);
        if let Some(job) = registry
            .jobs
            .iter()
            .find(|job| &job.run == run && &job.call == call)
        {
            if job.state.lock().unwrap().transferred.is_none() {
                return Err(TransferError::UnknownForeground);
            }
            return Ok(json!({"task_id":job.id,"started":true}));
        }
        if registry
            .admitted
            .iter()
            .any(|(admitted_run, admitted_call, _)| admitted_run == run && admitted_call == call)
        {
            return Err(TransferError::ReceiptExpired);
        }
        if registry.admitted.len() >= 128 {
            return Err(TransferError::ReceiptCapacity);
        }
        let Some(entry) = registry
            .foreground
            .iter()
            .find(|entry| &entry.run == run && &entry.call == call)
            .cloned()
        else {
            return Err(TransferError::UnknownForeground);
        };
        let mut state = entry.state.lock().unwrap();
        if entry.origin.output_budget_bytes() < minimum_task_budget(run, call) {
            return Err(TransferError::ReceiptCapacity);
        }
        if !matches!(state.phase, Phase::Running)
            || state.transferred.is_some()
            || state.exit_observed
            || entry.origin.check_active().is_err()
        {
            return Err(TransferError::NotRunning);
        }
        let Some(deadline) = entry.origin.deadline() else {
            return Err(TransferError::NotRunning);
        };
        let eviction = command::admit(
            registry
                .jobs
                .iter()
                .map(|job| job.state.lock().unwrap().phase.finished_at()),
        )
        .map_err(|_| TransferError::Capacity)?;
        let active = Slot::reserve(&HOST_ACTIVE, 8).map_err(|_| TransferError::Capacity)?;
        let record = Slot::reserve(&HOST_RECORDS, 128).map_err(|_| TransferError::Capacity)?;
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| TransferError::IdExhausted)?;
        // Recheck under the registry/state lock after reservations so a
        // revocation or cancellation cannot be overtaken by commit.
        if !self.0.authority.live() {
            return Err(TransferError::InactiveScope);
        }
        if entry.origin.check_active().is_err()
            || state.exit_observed
            || state.transferred.is_some()
            || !matches!(state.phase, Phase::Running)
        {
            return Err(TransferError::NotRunning);
        }
        let task_id = format!("t{id:x}");
        let task = Arc::new(Task {
            id: task_id.clone(),
            run: entry.run.clone(),
            call: entry.call.clone(),
            notification: None,
            state: entry.state.clone(),
            changed: entry.changed.clone(),
            _record: record,
        });
        if let Some(index) = eviction {
            registry.jobs.swap_remove(index);
        }
        registry
            .admitted
            .push((entry.run.clone(), entry.call.clone(), deadline));
        registry.jobs.push(task);
        registry
            .foreground
            .retain(|candidate| !Arc::ptr_eq(candidate, &entry));
        state.active = Some(active);
        state.transferred = Some(task_id.clone());
        state.background = true;
        entry.changed.notify_all();
        drop(state);
        Ok(json!({"task_id":task_id,"started":true}))
    }

    /// Stop admission and request cancellation without waiting for reaping.
    pub fn request_close(&self) {
        self.0.authority.revoked.store(true, Ordering::Release);
        let (jobs, foreground) = {
            let mut registry = self.0.registry.lock().unwrap();
            registry.closed = true;
            (registry.jobs.clone(), registry.foreground.clone())
        };
        for job in &jobs {
            if let Some((_, notice)) = &job.notification {
                notice.collect();
            }
            job.stop();
        }
        for entry in &foreground {
            entry.stop();
        }
    }

    /// False means cleanup is still owned.
    pub fn close(&self) -> bool {
        self.request_close();
        let (jobs, foreground) = {
            let registry = self.0.registry.lock().unwrap();
            (registry.jobs.clone(), registry.foreground.clone())
        };
        let deadline = Instant::now() + CLEANUP_GRACE;
        for job in &jobs {
            let _ = job.wait(deadline, None);
        }
        for entry in &foreground {
            let mut state = entry.state.lock().unwrap();
            while state.phase.finished_at().is_none() && state.transferred.is_none() {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                state = entry.changed.wait_timeout(state, left.min(TICK)).unwrap().0;
            }
        }
        let mut registry = self.0.registry.lock().unwrap();
        registry
            .jobs
            .retain(|job| job.state.lock().unwrap().phase.finished_at().is_none());
        registry.foreground.retain(|entry| {
            let state = entry.state.lock().unwrap();
            state.phase.finished_at().is_none() && state.transferred.is_none()
        });
        registry.jobs.is_empty() && registry.foreground.is_empty()
    }

    /// Sweep retained payloads independently of session activity. A busy
    /// registry is already being serviced and can wait until the next sweep.
    pub fn expire_records(&self, now: Instant) {
        if let Ok(mut registry) = self.0.registry.try_lock() {
            registry.prune(now);
        }
    }

    /// Prevent idle reclamation during execution and unresolved cleanup.
    pub fn busy(&self) -> bool {
        let mut registry = self.0.registry.lock().unwrap();
        registry.prune(Instant::now());
        registry
            .jobs
            .iter()
            .any(|task| task.state.lock().unwrap().phase.finished_at().is_none())
            || registry.foreground.iter().any(|entry| entry.active())
    }
}

impl Drop for SessionTasks {
    fn drop(&mut self) {
        self.close();
    }
}

impl Local {
    fn open_registry(&self) -> ResultOf<std::sync::MutexGuard<'_, Registry>> {
        let registry = self.registry.lock().unwrap();
        let live = self.authority.live();
        if registry.closed {
            return Err("session closed");
        }
        if !live {
            return Err("inactive task scope");
        }
        Ok(registry)
    }

    fn list_tasks(&self) -> ResultOf<Value> {
        Ok(self.open_registry()?.list())
    }

    fn find_task(&self, id: &str) -> ResultOf<Arc<Task>> {
        self.open_registry()?.find(id)
    }

    fn output_tasks(
        &self,
        id: &str,
        stream: Option<&str>,
        offset: u64,
        size: usize,
    ) -> ResultOf<Value> {
        let job = self.find_task(id)?;
        output_page(&job, stream, offset, size)
    }

    fn stop_task(&self, id: &str) -> ResultOf<Value> {
        let job = self.find_task(id)?;
        Ok(stop_snapshot(&job))
    }

    fn inspect(
        &self,
        action: &str,
        task_id: Option<&str>,
        stream: Option<&str>,
        offset: u64,
    ) -> ResultOf<Value> {
        let mut registry = self.open_registry()?;
        match action {
            "list" => {
                if task_id.is_some() || stream.is_some() || offset != 0 {
                    return Err("unexpected argument for task action");
                }
                Ok(registry.list())
            }
            "output" => {
                let id = task_id.ok_or("missing task id")?;
                let job = registry.find(id)?;
                drop(registry);
                output_page(&job, stream, offset, PAGE)
            }
            "stop" => {
                if stream.is_some() || offset != 0 {
                    return Err("unexpected argument for task action");
                }
                let id = task_id.ok_or("missing task id")?;
                let job = registry.find(id)?;
                drop(registry);
                Ok(stop_snapshot(&job))
            }
            _ => Err("invalid task action"),
        }
    }

    fn check(&self, call: &ToolCall, context: &ToolContext) -> ResultOf<()> {
        if context.session() != Some(&self.session)
            || context.run() != Some(call.run())
            || context.deadline().is_none()
            || !self.authority.live()
            || context.check_active().is_err()
        {
            return Err("inactive task scope");
        }
        Ok(())
    }

    fn foreground(
        &self,
        call: &ToolCall,
        context: &ToolContext,
        args: &Value,
    ) -> Result<(String, bool), Failure> {
        let prepared = self.exec.foreground_command(args, context)?;
        let mut command = prepared.command;
        #[cfg(target_os = "macos")]
        let scratch = prepared._scratch;
        let state = Arc::new(Mutex::new(State::default()));
        let changed = Arc::new(Condvar::new());
        let entry = Arc::new(Foreground {
            run: call.run().clone(),
            call: call.call().clone(),
            origin: context.clone(),
            state: state.clone(),
            changed: changed.clone(),
        });
        let mut registry = self.registry.lock().unwrap();
        if registry.closed || !self.authority.live() {
            return Err(Failure::Inactive);
        }
        if context.session() != Some(&self.session)
            || context.run() != Some(call.run())
            || context.deadline().is_none()
        {
            return Err(Failure::Inactive);
        }
        check_active(context)?;
        registry.prune(Instant::now());
        let worker_state = state.clone();
        let worker_changed = changed.clone();
        let origin = context.clone();
        let authority = self.authority.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        #[cfg(target_os = "macos")]
        let worker_scratch = scratch;
        thread::Builder::new()
            .spawn(move || {
                #[cfg(target_os = "macos")]
                let _scratch = worker_scratch;
                if let Ok(child) = rx.recv() {
                    supervise(child, worker_state, worker_changed, origin, authority, None);
                }
            })
            .map_err(|_| Failure::Spawn)?;
        let child = command.spawn().map_err(|_| Failure::Spawn)?;
        if let Err(failed) = tx.send(child) {
            let mut child = failed.0;
            terminate_process_group(&mut child);
            retain_process_until_reaped(&mut child);
            return Err(Failure::Spawn);
        }
        registry.foreground.push(entry.clone());
        drop(registry);
        let mut state = state.lock().unwrap();
        let outcome = loop {
            if let Some(task_id) = &state.transferred {
                let receipt = json!({"task_id": task_id, "started": true}).to_string();
                break Ok((receipt, false));
            }
            if let Some(outcome) = state.foreground.take() {
                break outcome;
            }
            state = changed.wait(state).unwrap();
        };
        drop(state);
        self.registry
            .lock()
            .unwrap()
            .foreground
            .retain(|candidate| !Arc::ptr_eq(candidate, &entry));
        outcome
    }

    fn start(&self, call: &ToolCall, context: &ToolContext, args: &Value) -> ResultOf<Value> {
        self.check(call, context)?;
        if context.output_budget_bytes() < minimum_task_budget(call.run(), call.call()) {
            return Err("task output budget too small");
        }
        let delivery = match args.get("delivery") {
            None => None,
            Some(v) if self.schedule.is_some() && v == "steer" => Some(Delivery::Steer),
            Some(v) if self.schedule.is_some() && v == "queue" => Some(Delivery::Queue),
            _ => return Err("unsupported task delivery"),
        };
        let scope = match delivery {
            None => "exec:background",
            Some(Delivery::Queue) => "exec:background:queue",
            Some(Delivery::Steer) => "exec:background:steer",
        };
        if context.scope().as_str() != scope
            || args["background"] != true
            || args
                .as_object()
                .is_none_or(|obj| obj.len() != 2 + usize::from(delivery.is_some()))
        {
            return Err("invalid background command scope or arguments");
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
        let prepared = self
            .exec
            .prepare_command(&argv, None, CommandMode::Exec)
            .map_err(|_| "command preparation failed")?;
        let mut command = prepared.command;
        #[cfg(target_os = "macos")]
        let scratch = prepared._scratch;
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
        let eviction = command::admit(
            registry
                .jobs
                .iter()
                .map(|job| job.state.lock().unwrap().phase.finished_at()),
        )?;
        let active = Slot::reserve(&HOST_ACTIVE, 8).map_err(|_| {
            "background command limit reached: up to 8 active commands per server; wait for one to finish"
        })?;
        if let Some(index) = eviction {
            registry.jobs.swap_remove(index);
        }
        let record = Slot::reserve(&HOST_RECORDS, 128).map_err(|_| {
            "background command history limit reached: up to 128 retained commands per server; finish a command first"
        })?;
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| "task ids exhausted")?;
        let state = Arc::new(Mutex::new(State {
            active: Some(active),
            background: true,
            ..State::default()
        }));
        let changed = Arc::new(Condvar::new());
        let job = Arc::new(Task {
            id: format!("t{id:x}"),
            run: call.run().clone(),
            call: call.call().clone(),
            notification: self
                .schedule
                .as_ref()
                .zip(delivery)
                .map(|(schedule, mode)| {
                    (
                        schedule.clone(),
                        schedule.register(call.run().clone(), mode),
                    )
                }),
            state: state.clone(),
            changed: changed.clone(),
            _record: record,
        });
        let worker = job.clone();
        let worker_state = state;
        let worker_changed = changed;
        let origin = context.clone();
        let authority = self.authority.clone();
        // Reserve the worker before creating any process. A failed spawn closes
        // the sender; a failed handoff returns ownership to the caller.
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        #[cfg(target_os = "macos")]
        let worker_scratch = scratch;
        thread::Builder::new()
            .spawn(move || {
                #[cfg(target_os = "macos")]
                let _scratch = worker_scratch;
                if let Ok(child) = rx.recv() {
                    supervise(
                        child,
                        worker_state,
                        worker_changed,
                        origin,
                        authority,
                        Some(worker),
                    );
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

struct MonitorResult {
    value: Value,
    foreground_failure: Option<Failure>,
}

fn format_foreground_result(
    result: &Value,
    out: &CapturedOutput,
    err: &CapturedOutput,
    context: &ToolContext,
) -> Result<(String, bool), Failure> {
    let mut text = String::from_utf8_lossy(&out.bytes).into_owned();
    if !err.bytes.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&err.bytes));
    }
    let mut truncated = out.truncated || err.truncated || !out.eof || !err.eof;
    if text.len() > context.output_budget_bytes() {
        let mut end = context.output_budget_bytes();
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        truncated = true;
    }
    if truncated {
        text.push_str("\n[output truncated]");
    }
    let code = result["exit_code"].as_i64().map(|code| code as i32);
    let success = result["status"].as_str() == Some("exited") && code == Some(0);
    if success {
        Ok((text, truncated))
    } else {
        Err(Failure::Exit(text, truncated, code))
    }
}

fn supervise(
    mut child: Child,
    state: Arc<Mutex<State>>,
    changed: Arc<Condvar>,
    origin: ToolContext,
    authority: Arc<Authority>,
    task: Option<Arc<Task>>,
) {
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let mut foreground_capture = task.is_none().then(|| {
        [
            CapturedOutput::new(HOST_EXEC_OUTPUT_LIMIT),
            CapturedOutput::new(HOST_EXEC_OUTPUT_LIMIT),
        ]
    });
    let result = if !both_pipes_nonblocking(set_nonblocking(&stdout), set_nonblocking(&stderr)) {
        // Never drain potentially blocking descriptors. The same supervisor
        // must still confirm both leader reaping and process group removal.
        drop((stdout, stderr));
        monitor(
            &mut child,
            &mut [],
            &state,
            &changed,
            &origin,
            &authority,
            None,
        )
    } else {
        monitor(
            &mut child,
            &mut [&mut stdout, &mut stderr],
            &state,
            &changed,
            &origin,
            &authority,
            foreground_capture.as_mut(),
        )
    };
    let MonitorResult {
        value: result,
        foreground_failure,
    } = result;
    let foreground = foreground_capture.map(|capture| match foreground_failure {
        Some(failure) => Err(failure),
        None => format_foreground_result(&result, &capture[0], &capture[1], &origin),
    });
    let notify = task.as_ref().is_some_and(|job| job.notification.is_some())
        && authority.live()
        && !origin.is_cancelled();
    let mut state = state.lock().unwrap();
    let active = state.active.take();
    drop(active);
    let now = Instant::now();
    state.phase = Phase::Finished(now, result);
    if let Some(job) = task.as_ref() {
        if let Some((schedule, notice)) = &job.notification
            && notify
        {
            let mut summary = job.snapshot(&state);
            summary["kind"] = json!("background_command_completion");
            // The envelope reports completion of observation, not command success.
            let id =
                nxa_core::RequestId::new(format!("command-{}", job.id)).expect("bounded task id");
            if let Ok(result) = ChildCompletion::new(
                job.run.clone(),
                id,
                ChildStatus::Completed,
                summary.to_string(),
                false,
            ) {
                schedule.complete(notice, result, now);
            }
        }
    } else if state.transferred.is_none() {
        state.foreground = foreground;
    }
    changed.notify_all();
}

fn monitor(
    child: &mut Child,
    pipes: &mut [&mut dyn Read],
    state: &Arc<Mutex<State>>,
    changed: &Condvar,
    origin: &ToolContext,
    authority: &Authority,
    mut foreground: Option<&mut [CapturedOutput; 2]>,
) -> MonitorResult {
    let group = rustix::process::Pid::from_child(child);
    let mut buffers = [
        CapturedOutput::new(DRAIN_QUANTUM),
        CapturedOutput::new(DRAIN_QUANTUM),
    ];
    let mut exit: Option<ExitStatus> = None;
    let mut reason = pipes.is_empty().then_some("cleanup_failed");
    if reason.is_some() {
        state.lock().unwrap().exit_observed = true;
    }
    let mut cleanup = None;
    let mut check_root = Instant::now();
    let mut group_gone = false;
    loop {
        if exit.is_none() {
            let mut observed = state.lock().unwrap();
            match child.try_wait() {
                Ok(status) => {
                    if status.is_some() {
                        observed.exit_observed = true;
                    }
                    drop(observed);
                    exit = status;
                }
                Err(_) => {
                    observed.exit_observed = true;
                    drop(observed);
                    reason = Some("cleanup_failed");
                }
            }
        }
        let now = Instant::now();
        if exit.is_none() && reason.is_none() {
            let mut observed = state.lock().unwrap();
            if matches!(observed.phase, Phase::Stopping) || origin.is_cancelled() {
                observed.exit_observed = true;
                drop(observed);
                reason = Some("cancelled");
            } else if origin.check_active().is_err() {
                observed.exit_observed = true;
                drop(observed);
                reason = Some("timed_out");
            } else {
                drop(observed);
                if now >= check_root {
                    check_root = now + Duration::from_millis(100);
                    if !authority.live() {
                        reason = Some("cancelled");
                        state.lock().unwrap().exit_observed = true;
                    }
                }
            }
        }
        if cleanup.is_none() && (reason.is_some() || exit.is_some()) {
            terminate_process_group(child);
            cleanup = Some(now + CLEANUP_GRACE);
        }
        let mut busy = false;
        for (i, (pipe, buffer)) in pipes.iter_mut().zip(&mut buffers).enumerate() {
            if buffer.eof {
                continue;
            }
            buffer.bytes.clear();
            if drain_pipe(pipe, buffer).is_err() {
                reason = Some("cleanup_failed");
                buffer.eof = true;
                state.lock().unwrap().exit_observed = true;
            }
            if buffer.eof
                && let Some(captures) = foreground.as_mut()
            {
                captures[i].eof = true;
            }
            if !buffer.bytes.is_empty() {
                busy = true;
                state.lock().unwrap().pipes[i].append(&buffer.bytes);
                if let Some(captures) = foreground.as_mut() {
                    captures[i].append(&buffer.bytes);
                }
            }
        }
        if let Some(status) = exit {
            if !group_gone {
                group_gone =
                    rustix::process::test_kill_process_group(group) == Err(rustix::io::Errno::SRCH);
            }
            if group_gone && buffers[..pipes.len()].iter().all(|b| b.eof) {
                let result = match (reason, status.signal()) {
                    (Some("cleanup_failed"), _) => "cleanup_failed",
                    (Some(cause), Some(9)) => cause,
                    (_, Some(_)) => "signalled",
                    _ => "exited",
                };
                let foreground_failure = match reason {
                    Some("cancelled") => Some(Failure::Cancelled),
                    Some("timed_out") => Some(Failure::TimedOut),
                    Some("cleanup_failed") => Some(Failure::Output),
                    _ => None,
                };
                return MonitorResult {
                    value: json!({"status":result,"exit_code":status.code(),"signal":status.signal()}),
                    foreground_failure,
                };
            }
        }
        if cleanup.is_some_and(|until| now >= until) {
            let mut guard = state.lock().unwrap();
            guard.exit_observed = true;
            if guard.background || guard.transferred.is_some() {
                guard.phase = Phase::CleanupPending;
                reason = Some("cleanup_failed");
                changed.notify_all();
            }
        }
        if !busy {
            thread::sleep(TICK);
        }
    }
}
