//! The reader stays available for cancellation while Docker operations run.
use super::{CAPABILITY, MAX_PENDING, Reply, Request, VERSION, read_frame, write_frame};
use crate::allocation::validate_projects;
use crate::workload::{Cleanup, integrated_registrations};
use nxa_config::ToolsSettings;
use nxa_core::{
    ApprovedScope, BackendState, CallId, CancellationToken, EffectState, Evidence, ExecutionStatus,
    NormalizedArgs, RunId, ToolCall, ToolContext, ToolOutcome, ToolRegistration, TurnId,
};
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Slot {
    tools: Vec<ToolRegistration>,
    cleanup: Cleanup,
}

#[derive(Default)]
struct State {
    slots: HashMap<u64, Arc<Slot>>,
    pending: HashMap<u64, CancellationToken>,
    stopping: bool,
}

impl State {
    fn stop(&mut self) {
        self.stopping = true;
        for token in self.pending.values() {
            token.cancel();
        }
    }
}

fn send(id: u64, reply: Reply) -> io::Result<()> {
    write_frame(&(id, reply), &mut io::stdout().lock())
}

pub(super) fn serve() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let (mut last, hello): (u64, Request) = read_frame(&mut input)?;
    if last != 1
        || !matches!(hello, Request::Hello {version, capability}
        if version == VERSION && capability == CAPABILITY)
    {
        return send(last, Reply::Refused);
    }
    send(
        last,
        Reply::Ready {
            version: VERSION,
            capability: CAPABILITY.to_owned(),
        },
    )?;

    let state = Mutex::new(State::default());
    let result = std::thread::scope(|scope| {
        let result = loop {
            let (id, request): (u64, Request) = match read_frame(&mut input) {
                Ok(frame) => frame,
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => break Ok(()),
                Err(e) => break Err(e),
            };
            let mut guard = state.lock().expect("backend state");
            if guard.stopping {
                break Err(ErrorKind::BrokenPipe.into());
            }
            if let (0, Request::Cancel { target }) = (id, &request) {
                if let Some(token) = guard.pending.get(target) {
                    token.cancel();
                }
                continue;
            }
            // A duplicate ID cannot safely receive even a refusal: that
            // could be mistaken for the original mutation's acknowledgement.
            if id <= last || matches!(request, Request::Hello { .. } | Request::Cancel { .. }) {
                break Err(ErrorKind::InvalidData.into());
            }
            last = id;
            if guard.pending.len() >= MAX_PENDING {
                drop(guard);
                if let Err(e) = send(id, Reply::Refused) {
                    break Err(e);
                }
                continue;
            }
            let token = CancellationToken::new();
            guard.pending.insert(id, token.clone());
            drop(guard);
            let shared = &state;
            let received = Instant::now();
            let job = std::thread::Builder::new().spawn_scoped(scope, move || {
                let reply =
                    dispatch(shared, id, request, received, token).unwrap_or(Reply::Refused);
                let mut guard = shared.lock().expect("backend state");
                if !guard.stopping && send(id, reply).is_err() {
                    guard.stop();
                }
                guard.pending.remove(&id);
            });
            if let Err(e) = job {
                break Err(e);
            }
        };
        state.lock().expect("backend state").stop();
        result
    });
    // Scoped jobs have released their references. Unconfirmed cleanup leaves
    // ownership records intact and prevents the next session from starting.
    let mut clean = true;
    for slot in state
        .into_inner()
        .expect("backend state")
        .slots
        .into_values()
    {
        clean &= Arc::try_unwrap(slot).is_ok_and(|s| s.cleanup.close().is_ok());
    }
    result?;
    if !clean {
        return Err(io::Error::other("container cleanup unconfirmed"));
    }
    Ok(())
}

/// `None` is only valid before a tool starts. After dispatch always preserve
/// the observed outcome, including unknown effects and worker provenance.
fn dispatch(
    shared: &Mutex<State>,
    id: u64,
    request: Request,
    received: Instant,
    token: CancellationToken,
) -> Option<Reply> {
    match request {
        Request::Resolve { reference } => {
            let image = crate::resolve_local_image_integrated(&reference).ok()?;
            Some(Reply::Resolved { image })
        }
        Request::Open {
            root,
            gateway,
            workload,
            projects,
            read_only,
            network,
            list_entry_limit,
            search_file_bytes,
        } => {
            validate_projects(&root, &projects).ok()?;
            let home = std::env::var_os("HOME").and_then(|p| std::fs::canonicalize(p).ok());
            if token.is_cancelled()
                || !root.is_dir()
                || crate::workload::is_protected_workspace(&root, home.as_deref())
            {
                return None;
            }
            let settings = ToolsSettings {
                network_access: network,
                permission_mode: None,
                list_entry_limit,
                search_file_bytes,
            };
            let (tools, cleanup) = integrated_registrations(
                &root, &gateway, &workload, &settings, read_only, &projects,
            )
            .ok()?;
            let mut guard = shared.lock().expect("backend state");
            if guard.stopping || token.is_cancelled() {
                drop(guard);
                drop(tools);
                drop(cleanup);
                return None;
            }
            guard.slots.insert(id, Arc::new(Slot { tools, cleanup }));
            Some(Reply::Opened { slot: id })
        }
        Request::Close { slot } => {
            let mut guard = shared.lock().expect("backend state");
            if Arc::strong_count(guard.slots.get(&slot)?) != 1 {
                return None;
            }
            let slot = Arc::try_unwrap(guard.slots.remove(&slot)?).ok()?;
            drop(guard);
            slot.cleanup.close().ok()?;
            Some(Reply::Closed)
        }
        Request::Call {
            slot,
            tool,
            args,
            output_limit,
            timeout_ms,
        } => {
            if !(1..=86_400_000).contains(&timeout_ms) {
                return None;
            }
            let timeout = Duration::from_millis(timeout_ms);
            let slot = shared
                .lock()
                .expect("backend state")
                .slots
                .get(&slot)?
                .clone();
            let port = slot
                .tools
                .iter()
                .map(ToolRegistration::port)
                .find(|p| p.describe().id().name() == tool)?;
            let scope = port.bind_dispatch_scope(ApprovedScope::new("/workspace").ok()?)?;
            let context = ToolContext::new(output_limit, timeout, false, scope)
                .ok()?
                .with_control(token, received.checked_add(timeout)?);
            if !crate::worker_protocol::parse_unique(args.as_bytes())
                .ok()?
                .is_object()
            {
                return None;
            }
            let call = ToolCall::new(
                RunId::new("companion").ok()?,
                TurnId::new("companion").ok()?,
                CallId::new(format!("call-{id}")).ok()?,
                port.describe().id().clone(),
                NormalizedArgs::new(args).ok()?,
            );
            // The integrated port enforces read-only mode, scope, deadlines,
            // cancellation, and the exact operation schema before Docker I/O.
            let outcome = port
                .execute(&call, &context)
                .enforce_budget(output_limit)
                .expect("validated context budget");
            Some(outcome_reply(
                outcome,
                port.backend_state() == BackendState::Unavailable,
            ))
        }
        Request::Hello { .. } | Request::Cancel { .. } => None,
    }
}

fn outcome_reply(outcome: ToolOutcome, unavailable: bool) -> Reply {
    let status = match outcome.status() {
        ExecutionStatus::Succeeded => "succeeded",
        ExecutionStatus::Failed => "failed",
        ExecutionStatus::Denied => "denied",
        ExecutionStatus::Cancelled => "cancelled",
        ExecutionStatus::TimedOut => "timed-out",
        ExecutionStatus::Interrupted => "interrupted",
    };
    let effect = match outcome.effect() {
        EffectState::NotStarted => "not-started",
        EffectState::KnownNotApplied => "known-not-applied",
        EffectState::KnownApplied => "known-applied",
        EffectState::Unknown => "unknown",
    };
    let evidence = match outcome.evidence() {
        Evidence::HostObserved => "host-observed",
        Evidence::PluginReported => "plugin-reported",
        Evidence::Uncertain => "uncertain",
    };
    Reply::Outcome {
        status: status.to_owned(),
        effect: effect.to_owned(),
        evidence: evidence.to_owned(),
        content: outcome.content().to_owned(),
        truncated: outcome.is_truncated(),
        unavailable,
    }
}
