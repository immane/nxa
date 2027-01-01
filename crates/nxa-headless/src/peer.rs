//! One private child per broker binding. The check path never opens a store.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use nxa_core::SessionId;
use nxa_runtime::SessionStoreHandle;
use nxa_session::{DirectorySessionStore, UnixStoreMode};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{FileType, OFlags, fcntl_getfl, fcntl_setfl, fstat};
use serde_json::{Value, json};

const CHECK: &str = "transport.check.v1";
const HISTORY: &str = "history.revision.v1";
const CALLBACK: Duration = Duration::from_secs(3);
const MAX_ID: u64 = 9_007_199_254_740_991;

// The trusted launcher owns both pipe ends and selects the only readable
// resource. No frame can supply a path, select an identity or switch targets.
pub(crate) struct HistoryBinding {
    _principal: String,
    _installation: String,
    epoch: u64,
    root: PathBuf,
    project: String,
    session: SessionId,
    generation: u64,
}

impl HistoryBinding {
    pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Option<Self> {
        let principal = args.next()?.into_string().ok()?;
        let installation = args.next()?.into_string().ok()?;
        let epoch = args.next()?.to_str()?.parse().ok()?;
        let root = PathBuf::from(args.next()?);
        let project = args.next()?.into_string().ok()?;
        let session = SessionId::new(args.next()?.into_string().ok()?).ok()?;
        let generation = args.next()?.to_str()?.parse().ok()?;
        if args.next().is_some()
            || !root.is_absolute()
            || generation == 0
            || !(1..=MAX_ID).contains(&epoch)
            || principal.is_empty()
            || principal.len() > 128
            || !principal
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || installation.len() != 64
            || !installation.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Self {
            _principal: principal,
            _installation: installation,
            epoch,
            root,
            project,
            session,
            generation,
        })
    }

    fn open(&self) -> Option<SessionStoreHandle> {
        let store = DirectorySessionStore::open_unix(&self.root, UnixStoreMode::Inspect)
            .ok()?
            .for_project(&self.project)
            .ok()?;
        Some(SessionStoreHandle::new(Box::new(store)))
    }

    fn revision(&self, store: &SessionStoreHandle) -> Option<u64> {
        let (project, revision, generation) = store.saved_identity(&self.session).ok()??;
        (project == self.project && generation == self.generation).then_some(revision)
    }

    fn inspect(
        &self,
        store: &SessionStoreHandle,
        input: &mut BufReader<Input>,
        id: u64,
        deadline: Instant,
    ) -> io::Result<()> {
        let reply = |status: &str, until| {
            send(json!({"v":2,"kind":"reply","id":id,"status":status}), until)
        };
        let Some(revision) = self.revision(store) else {
            return reply("denied", deadline);
        };
        let challenge = nonce().map_err(|_| io::ErrorKind::Other)?;
        let deadline = deadline.min(Instant::now() + CALLBACK);
        send(
            json!({"v":2,"kind":"callback","id":id,"op":HISTORY,"challenge":challenge}),
            deadline,
        )?;
        let result = receive(input, deadline)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        if result["v"] != 2 || result["id"].as_u64() != Some(id) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        match (result["kind"].as_str(), result.as_object().map(|m| m.len())) {
            (Some("cancel"), Some(3)) => return reply("cancelled", deadline),
            (Some("result"), Some(5)) if result["challenge"] == challenge => {}
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
        match result["action"].as_str() {
            Some("continue") if self.revision(store) == Some(revision) => send(
                json!({"v":2,"kind":"reply","id":id,
                    "status":"completed","revision":revision.to_string()}),
                deadline,
            ),
            Some("continue" | "deny") => reply("denied", deadline),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

fn nonce() -> Result<String, &'static str> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "unavailable")?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn wait(fd: &impl AsFd, flags: PollFlags, deadline: Instant) -> io::Result<()> {
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(io::ErrorKind::TimedOut)?;
        let timeout = Timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos() as _,
        };
        let mut fds = [PollFd::new(fd, flags)];
        match poll(&mut fds, Some(&timeout)) {
            Err(rustix::io::Errno::INTR) | Ok(0) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => return Ok(()),
        }
    }
}

// Bound every refill, including a partial line while callbacks are outstanding.
struct Input(Instant);

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        wait(&io::stdin(), PollFlags::IN, self.0)?;
        rustix::io::read(io::stdin(), buf).map_err(Into::into)
    }
}

fn send(frame: Value, deadline: Instant) -> io::Result<()> {
    let deadline = deadline.min(Instant::now() + CALLBACK);
    let mut bytes = serde_json::to_vec(&frame)?;
    bytes.push(b'\n');
    let mut rest = bytes.as_slice();
    while !rest.is_empty() {
        wait(&io::stdout(), PollFlags::OUT, deadline)?;
        match rustix::io::write(io::stdout(), rest) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => rest = &rest[n..],
            Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn capability(name: &str) -> bool {
    let Some((stem, revision)) = name.rsplit_once(".v") else {
        return false;
    };
    name.len() <= 128
        && !revision.is_empty()
        && !revision.starts_with('0')
        && revision.bytes().all(|b| b.is_ascii_digit())
        && stem.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn list(
    value: &Value,
    max: usize,
    valid: impl Fn(&Value) -> bool,
) -> Result<&[Value], &'static str> {
    let entries = value.as_array().ok_or("invalid-hello")?;
    if entries.len() > max
        || entries
            .iter()
            .enumerate()
            .any(|(i, v)| !valid(v) || entries[..i].contains(v))
    {
        return Err("invalid-hello");
    }
    Ok(entries)
}

fn negotiate(frame: &Value, capability_id: &str) -> Result<bool, &'static str> {
    if frame.as_object().map(|m| m.len()) != Some(5) || frame["v"] != 2 || frame["kind"] != "hello"
    {
        return Err("invalid-hello");
    }
    let revisions = list(&frame["revisions"], 16, |v| {
        v.as_u64().is_some_and(|n| (1..=65535).contains(&n))
    })?;
    let valid = |v: &Value| v.as_str().is_some_and(capability);
    let required = list(&frame["required"], 32, valid)?;
    let optional = list(&frame["optional"], 32, valid)?;
    if revisions.is_empty() || required.iter().any(|v| optional.contains(v)) {
        return Err("invalid-hello");
    }
    if !revisions.iter().any(|v| v == 2) {
        return Err("unsupported-revision");
    }
    if required.iter().any(|v| v != capability_id) {
        return Err("unsupported-capability");
    }
    Ok(!required.is_empty() || optional.iter().any(|v| v == capability_id))
}

fn receive(input: &mut BufReader<Input>, deadline: Instant) -> io::Result<Option<Value>> {
    input.get_mut().0 = deadline;
    let mut line = String::new();
    if input
        .by_ref()
        .take(nxa_wire::MAX_FRAME_BYTES as u64)
        .read_line(&mut line)?
        == 0
    {
        return Ok(None);
    }
    if !line.ends_with('\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let frame = nxa_validation::parse_document_object(&line, nxa_wire::MAX_FRAME_BYTES)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(Some(frame))
}

pub(crate) fn serve(binding: Option<HistoryBinding>) -> io::Result<()> {
    let mut deadline = Instant::now() + Duration::from_secs(10);
    for mode in [fstat(io::stdin())?.st_mode, fstat(io::stdout())?.st_mode] {
        if FileType::from_raw_mode(mode) != FileType::Fifo {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    fcntl_setfl(io::stdout(), fcntl_getfl(io::stdout())? | OFlags::NONBLOCK)?;
    let mut input = BufReader::new(Input(deadline));
    let capability_id = if binding.is_some() { HISTORY } else { CHECK };
    let mut history = None;
    let mut enabled = None;
    let mut last = 0;
    let mut pending: Vec<(u64, Instant)> = Vec::new();
    loop {
        let Some(frame) = receive(&mut input, deadline)? else {
            return if enabled.is_some() && pending.is_empty() {
                Ok(())
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        };
        if enabled.is_none() {
            let result = negotiate(&frame, capability_id).and_then(|accepted| {
                if accepted && let Some(scope) = &binding {
                    let store = scope.open().ok_or("not-granted")?;
                    scope.revision(&store).ok_or("not-granted")?;
                    history = Some(store);
                }
                Ok((accepted, nonce()?))
            });
            let (accepted, connection) = match result {
                Ok(value) => value,
                Err(code) => {
                    send(json!({"v":2,"kind":"refused","code":code}), deadline)?;
                    return Err(io::ErrorKind::InvalidData.into());
                }
            };
            let ids = if accepted { &[capability_id][..] } else { &[] };
            let epoch = binding.as_ref().map_or(1, |scope| scope.epoch);
            send(
                json!({"v":2,"kind":"ready","revision":2,"epoch":epoch,
                "connection":connection,
                "supported":ids,"granted":ids,"execution":{"backend":"none","permission_mode":null}}),
                deadline,
            )?;
            enabled = Some(accepted);
        } else {
            let id = frame["id"]
                .as_u64()
                .filter(|n| (1..=MAX_ID).contains(n))
                .ok_or(io::ErrorKind::InvalidData)?;
            if enabled != Some(true) || frame["v"] != 2 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let kind = frame["kind"].as_str();
            if let Some(scope) = &binding {
                let store = history.as_ref().ok_or(io::ErrorKind::PermissionDenied)?;
                let fields = frame.as_object().map(|m| m.len());
                if kind != Some("request") || fields != Some(4) || frame["op"] != HISTORY {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                return scope.inspect(store, &mut input, id, deadline);
            }
            let status = match (kind, frame.as_object().map(|m| m.len())) {
                (Some("request"), Some(4)) if frame["op"] == CHECK && id > last => {
                    last = id;
                    if pending.len() == 8 {
                        Some("busy")
                    } else {
                        let expires = Instant::now() + CALLBACK;
                        pending.push((id, expires));
                        send(
                            json!({"v":2,"kind":"event","id":id,"state":"started"}),
                            deadline.min(expires),
                        )?;
                        send(
                            json!({"v":2,"kind":"callback","id":id}),
                            deadline.min(expires),
                        )?;
                        None
                    }
                }
                (Some("result" | "cancel"), Some(3)) => {
                    if let Some(index) = pending.iter().position(|(key, _)| *key == id) {
                        pending.swap_remove(index);
                        Some(if kind == Some("cancel") {
                            "cancelled"
                        } else {
                            "completed"
                        })
                    } else {
                        Some("stale")
                    }
                }
                _ => return Err(io::ErrorKind::InvalidData.into()),
            };
            if let Some(status) = status {
                send(
                    json!({"v":2,"kind":"reply","id":id,"status":status}),
                    deadline,
                )?;
            }
        }
        deadline = pending
            .iter()
            .map(|(_, end)| *end)
            .min()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(60));
    }
}
