//! The trusted external backend owns storage and atomic compare-and-swap.
//! Core owns dispatch, capture ordering and independent operator restoration.
use super::{Peer, Server, fields, label, valid_installation};
use crate::http::{MAX_BODY_BYTES, Request, Response};
use crate::server::{body_json, error_response, json_response};
use nxa_core::{
    EffectState, Evidence, ExecutionStatus, ToolCall, ToolContext, ToolOutcome, ToolSpec,
};
use nxa_tools::checkpoint::{
    CaptureAck, CaptureBinding, CaptureRequest, CheckpointError as Error, CheckpointId,
    CheckpointPort, CheckpointTracker, FileRevision, RestoreAck, RestoreGrant, RestoreRequest,
    TrackedMutationPort, tracked_mutation,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const CAPTURE: &str = "checkpoint.capture.v1";
pub(super) const RESTORE: &str = "checkpoint.restore.v1";
const EXECUTE: &str = "backend.execute.v1";
pub(in crate::server) type Workspace = Arc<Mutex<(CheckpointTracker, Backend)>>;

pub(in crate::server) struct Backend {
    peer: Arc<Peer>,
    timeout: Duration,
    until: Instant,
    started: Instant,
}

pub(super) fn install(
    server: &mut Server,
    peer: Arc<Peer>,
    backend: String,
    spec: ToolSpec,
    timeout: Duration,
) -> Result<(), &'static str> {
    let now = Instant::now();
    let workspace = Arc::new(Mutex::new((
        CheckpointTracker::new(),
        Backend {
            peer,
            timeout,
            until: now,
            started: now,
        },
    )));
    server
        .set_host_tools(backend, vec![tracked_mutation(spec, workspace.clone())])
        .map_err(|_| "cannot install tracked backend")?;
    server.peer_workspace = Some(workspace);
    Ok(())
}

fn revision(value: &FileRevision) -> Value {
    match value {
        FileRevision::Absent => Value::Null,
        FileRevision::Present(id) => json!(id),
    }
}

fn identity(b: &CaptureBinding, after: &FileRevision) -> Value {
    json!({"session":b.session,"run":b.run,"call":b.call,"file":b.path,
           "before":revision(&b.revision),"after":revision(after)})
}

impl Backend {
    fn request(&self, op: &str, body: Value) -> Result<Value, Error> {
        let remaining = self
            .until
            .checked_duration_since(Instant::now())
            .ok_or(Error::Unavailable)?;
        self.peer.call(op, body, remaining).ok_or(Error::Uncertain)
    }
}

impl CheckpointPort for Backend {
    fn capture(&mut self, request: &CaptureRequest) -> Result<CaptureAck, Error> {
        let binding = identity(&request.binding, &request.expected_after);
        let result = self.request(CAPTURE, json!({"action":"capture","binding":binding}))?;
        fields(&result, &["checkpoint", "binding"]).map_err(|_| Error::InvalidAck)?;
        if result["binding"] != binding {
            return Err(Error::InvalidAck);
        }
        Ok(CaptureAck {
            checkpoint: CheckpointId::new(
                label(&result["checkpoint"]).map_err(|_| Error::InvalidAck)?,
            )?,
            binding: request.binding.clone(),
            expected_after: request.expected_after.clone(),
        })
    }

    fn compare_and_restore(&mut self, request: &RestoreRequest) -> Result<RestoreAck, Error> {
        let target = json!({"checkpoint":request.checkpoint.as_str(),
            "binding":identity(&request.binding, &request.expected_current)});
        let result = self.request(RESTORE, target.clone())?;
        if result == json!({"conflict":true}) {
            return Err(Error::Conflict);
        }
        if result != json!({"restored":target}) {
            return Err(Error::Uncertain);
        }
        Ok(RestoreAck {
            checkpoint: request.checkpoint.clone(),
            binding: request.binding.clone(),
            restored: request.binding.revision.clone(),
        })
    }
}

impl TrackedMutationPort for Backend {
    fn plan(&mut self, call: &ToolCall, context: &ToolContext) -> Result<CaptureRequest, Error> {
        let args = nxa_validation::parse_document_object(call.args().as_str(), MAX_BODY_BYTES)
            .map_err(|_| Error::Invalid)?;
        fields(&args, &["path", "content"]).map_err(|_| Error::Invalid)?;
        let file = label(&args["path"]).map_err(|_| Error::Invalid)?;
        let content = args["content"].as_str().ok_or(Error::Invalid)?;
        self.until = Instant::now() + self.timeout;
        if let Some(deadline) = context.deadline() {
            self.until = self.until.min(deadline);
        }
        let session = context.session().ok_or(Error::Forbidden)?.as_str();
        let result = self.request(
            CAPTURE,
            json!({"action":"plan","session":session,
            "run":call.run().as_str(),"call":call.call().as_str(),"file":file,"content":content}),
        )?;
        fields(&result, &["before", "after"]).map_err(|_| Error::Invalid)?;
        let before = match result.get("before") {
            Some(Value::Null) => FileRevision::Absent,
            Some(Value::String(id)) => FileRevision::Present(id.clone()),
            _ => return Err(Error::Invalid),
        };
        context.check_active().map_err(|_| Error::Forbidden)?;
        Ok(CaptureRequest {
            binding: CaptureBinding::new(
                session,
                call.run().as_str(),
                call.call().as_str(),
                file,
                before,
            )?,
            expected_after: FileRevision::Present(
                result["after"].as_str().ok_or(Error::Invalid)?.into(),
            ),
        })
    }

    fn compare_and_apply(
        &mut self,
        call: &ToolCall,
        _: &ToolContext,
        ack: &CaptureAck,
    ) -> ToolOutcome {
        let target = json!({"checkpoint":ack.checkpoint.as_str(),
            "binding":identity(&ack.binding, &ack.expected_after)});
        let response = self.request(
            EXECUTE,
            json!({"action":"apply","target":target,
            "arguments_json":call.args().as_str()}),
        );
        let (status, effect, message) = match response {
            Ok(value) if value == json!({"applied":target}) => (
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                "tracked write applied",
            ),
            Ok(value) if value == json!({"conflict":true}) => (
                ExecutionStatus::Failed,
                EffectState::KnownNotApplied,
                "revision conflict",
            ),
            _ => (
                ExecutionStatus::Interrupted,
                EffectState::Unknown,
                "tracked write uncertain",
            ),
        };
        ToolOutcome::new(status, effect, Evidence::PluginReported, message, false)
            .expect("static outcome")
    }
}

// Called only after ordinary loopback operator authentication. This is not a
// controller operation and a callback can never initiate it.
pub(in crate::server) fn operator(server: &Server, request: &Request) -> Response {
    let refuse = || error_response(403, "operator action unavailable");
    let Some(body) = std::str::from_utf8(&request.body)
        .ok()
        .and_then(|s| nxa_validation::parse_document_object(s, MAX_BODY_BYTES).ok())
    else {
        return error_response(400, "invalid operator action");
    };
    if request.path == "/peer/operator/revoke" {
        if fields(&body, &["principal", "installation"]).is_err() {
            return refuse();
        }
        let (Ok(principal), Some(installation)) = (
            label(&body["principal"]),
            body["installation"]
                .as_str()
                .filter(|value| valid_installation(value)),
        ) else {
            return refuse();
        };
        let Some(control) = server
            .peer_controls
            .iter()
            .find(|control| control.matches(principal, installation))
        else {
            return refuse();
        };
        return if control.revoke() {
            json_response(200, body_json(json!({"revoked":true})))
        } else {
            error_response(409, "binding unavailable")
        };
    }
    let (Ok(session), Ok(run), Ok(call)) = (
        label(&body["session"]),
        label(&body["run"]),
        label(&body["call"]),
    ) else {
        return refuse();
    };
    if request.path == "/peer/operator/transfer" {
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        if fields(&body, &["session", "run", "call"]).is_ok()
            && let (Ok(run), Ok(call)) = (nxa_core::RunId::new(run), nxa_core::CallId::new(call))
        {
            return match server.transfer_foreground(session, &run, &call) {
                Ok(result) => json_response(200, body_json(result)),
                Err(error) => error_response(error.status(), "foreground transfer refused"),
            };
        }
        return refuse();
    }
    if request.path != "/peer/operator/restore"
        || fields(&body, &["session", "run", "call", "file", "checkpoint"]).is_err()
        || server
            .session(session)
            .is_none_or(|s| s.extension_owner.is_some())
    {
        return refuse();
    }
    let Some(workspace) = &server.peer_workspace else {
        return refuse();
    };
    let Ok(mut guard) = workspace.try_lock() else {
        return error_response(409, "workspace busy");
    };
    let (tracker, backend) = &mut *guard;
    let Some(checkpoint) = body["checkpoint"]
        .as_str()
        .and_then(|id| CheckpointId::new(id).ok())
    else {
        return refuse();
    };
    let Some(record) = tracker.checkpoint(&checkpoint) else {
        return refuse();
    };
    let binding = &record.binding;
    if binding.session != session
        || binding.run != run
        || binding.call != call
        || body["file"] != binding.path
        || !backend.peer.live()
        || !backend.peer.has(RESTORE)
    {
        return refuse();
    }
    let now = backend.started.elapsed().as_millis() as u64;
    backend.until = Instant::now() + backend.timeout.min(Duration::from_secs(5));
    let Ok(grant) = RestoreGrant::new(
        checkpoint,
        binding.clone(),
        record.expected_after.clone(),
        now + 5000,
    ) else {
        return refuse();
    };
    match tracker.restore(backend, &grant, now) {
        Ok(_) => json_response(200, body_json(json!({"restored":true}))),
        Err(Error::Conflict) => error_response(409, "checkpoint conflict"),
        Err(_) => error_response(503, "restore unconfirmed"),
    }
}
