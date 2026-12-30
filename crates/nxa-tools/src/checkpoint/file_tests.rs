#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nxa_core::{
    ApprovedScope, CallId, M0_REVISION, NormalizedArgs, RunId, SessionId, ToolCall, ToolContext,
    ToolId, TurnId,
};
use serde_json::json;

use super::*;

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct PrivateWorkspace(PathBuf);

impl PrivateWorkspace {
    fn new() -> (Self, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "nxa-checkpoint-files-{}-{}",
            std::process::id(),
            NEXT_WORKSPACE.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&base)
            .unwrap();
        let workspace = base.join("workspace");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&workspace)
            .unwrap();
        (Self(base), workspace.canonicalize().unwrap())
    }
}

impl Drop for PrivateWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct Saved {
    binding: CaptureBinding,
    expected_after: FileRevision,
    before: Option<Vec<u8>>,
}

struct FilePort {
    workspace: PathBuf,
    next: u64,
    saved: BTreeMap<CheckpointId, Saved>,
}

impl FilePort {
    fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            next: 0,
            saved: BTreeMap::new(),
        }
    }

    fn local_path(&self, raw: &str) -> Result<PathBuf, CheckpointError> {
        let path = PathBuf::from(raw);
        (path.is_absolute() && path.starts_with(&self.workspace))
            .then_some(path)
            .ok_or(CheckpointError::Forbidden)
    }

    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>, CheckpointError> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(CheckpointError::Unavailable),
        }
    }
}

fn revision(bytes: Option<&[u8]>) -> FileRevision {
    let Some(bytes) = bytes else {
        return FileRevision::Absent;
    };
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    FileRevision::Present(format!("r-{hash:016x}"))
}

fn call_args(call: &ToolCall) -> Result<(PathBuf, String), CheckpointError> {
    let args: serde_json::Value =
        serde_json::from_str(call.args().as_str()).map_err(|_| CheckpointError::Invalid)?;
    let path = args
        .get("path")
        .and_then(serde_json::Value::as_str)
        .ok_or(CheckpointError::Invalid)?;
    let content = args
        .get("content")
        .and_then(serde_json::Value::as_str)
        .ok_or(CheckpointError::Invalid)?;
    Ok((PathBuf::from(path), content.to_owned()))
}

impl CheckpointPort for FilePort {
    fn capture(&mut self, request: &CaptureRequest) -> Result<CaptureAck, CheckpointError> {
        let path = self.local_path(&request.binding.path)?;
        let before = self.read(&path)?;
        if revision(before.as_deref()) != request.binding.revision {
            return Err(CheckpointError::Conflict);
        }
        self.next += 1;
        let checkpoint = CheckpointId::new(format!("file-cp-{}", self.next))?;
        self.saved.insert(
            checkpoint.clone(),
            Saved {
                binding: request.binding.clone(),
                expected_after: request.expected_after.clone(),
                before,
            },
        );
        Ok(CaptureAck {
            binding: request.binding.clone(),
            expected_after: request.expected_after.clone(),
            checkpoint,
        })
    }

    fn compare_and_restore(
        &mut self,
        request: &RestoreRequest,
    ) -> Result<RestoreAck, CheckpointError> {
        let saved = self
            .saved
            .get(&request.checkpoint)
            .cloned()
            .ok_or(CheckpointError::Forbidden)?;
        if saved.binding != request.binding || saved.expected_after != request.expected_current {
            return Err(CheckpointError::Conflict);
        }
        let path = self.local_path(&request.binding.path)?;
        let current = self.read(&path)?;
        if revision(current.as_deref()) != request.expected_current {
            return Err(CheckpointError::Conflict);
        }
        match &saved.before {
            Some(bytes) => {
                std::fs::write(&path, bytes).map_err(|_| CheckpointError::Unavailable)?
            }
            None => match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(CheckpointError::Unavailable),
            },
        }
        Ok(RestoreAck {
            checkpoint: request.checkpoint.clone(),
            binding: saved.binding,
            restored: request.binding.revision.clone(),
        })
    }
}

impl TrackedMutationPort for FilePort {
    fn plan(
        &mut self,
        call: &ToolCall,
        context: &ToolContext,
    ) -> Result<CaptureRequest, CheckpointError> {
        let (path, content) = call_args(call)?;
        let path = self.local_path(path.to_str().ok_or(CheckpointError::Invalid)?)?;
        let session = context.session().ok_or(CheckpointError::Forbidden)?;
        let before = self.read(&path)?;
        let binding = CaptureBinding::new(
            session.as_str(),
            call.run().as_str(),
            call.call().as_str(),
            path.to_str().ok_or(CheckpointError::Invalid)?,
            revision(before.as_deref()),
        )?;
        Ok(CaptureRequest {
            binding,
            expected_after: revision(Some(content.as_bytes())),
        })
    }

    fn compare_and_apply(
        &mut self,
        call: &ToolCall,
        context: &ToolContext,
        ack: &CaptureAck,
    ) -> ToolOutcome {
        let apply = || -> Result<(), CheckpointError> {
            if context.run() != Some(call.run()) || context.check_active().is_err() {
                return Err(CheckpointError::Forbidden);
            }
            let saved = self
                .saved
                .get(&ack.checkpoint)
                .ok_or(CheckpointError::Forbidden)?;
            if saved.binding != ack.binding || saved.expected_after != ack.expected_after {
                return Err(CheckpointError::Conflict);
            }
            let (path, content) = call_args(call)?;
            if path.to_str() != Some(ack.binding.path.as_str()) {
                return Err(CheckpointError::Forbidden);
            }
            let path = self.local_path(&ack.binding.path)?;
            let current = self.read(&path)?;
            if revision(current.as_deref()) != ack.binding.revision
                || revision(Some(content.as_bytes())) != ack.expected_after
            {
                return Err(CheckpointError::Conflict);
            }
            std::fs::write(&path, content.as_bytes()).map_err(|_| CheckpointError::Unavailable)
        };
        match apply() {
            Ok(()) => ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                "written",
                false,
            )
            .unwrap(),
            Err(error) => ToolOutcome::new(
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                Evidence::HostObserved,
                match error {
                    CheckpointError::Conflict => "conflict",
                    _ => "not authorized",
                },
                false,
            )
            .unwrap(),
        }
    }
}

#[test]
fn tracked_write_captures_conflicts_on_restore_and_recovers_matching_revision() {
    let (_private, workspace) = PrivateWorkspace::new();
    let path = workspace.join("tracked.txt");
    std::fs::write(&path, b"before\n").unwrap();
    let path = path.canonicalize().unwrap();
    let workspace = Arc::new(Mutex::new((
        CheckpointTracker::new(),
        FilePort::new(workspace),
    )));
    let tool_id = ToolId::new("host_write", M0_REVISION).unwrap();
    let tool = tracked_mutation(
        ToolSpec::new(tool_id.clone(), "tracked write", r#"{"type":"object"}"#).unwrap(),
        Arc::clone(&workspace),
    );
    let run = RunId::new("run-tracked").unwrap();
    let call = ToolCall::new(
        run.clone(),
        TurnId::new("turn-tracked").unwrap(),
        CallId::new("call-tracked").unwrap(),
        tool_id,
        NormalizedArgs::new(
            json!({"path": path.to_str().unwrap(), "content": "after\n"}).to_string(),
        )
        .unwrap(),
    );
    let context = ToolContext::new(
        256,
        Duration::ZERO,
        false,
        ApprovedScope::new(nxa_permissions::file_scope(&path).unwrap()).unwrap(),
    )
    .unwrap()
    .with_source_scope(SessionId::new("session-tracked").unwrap(), run);

    let outcome = tool.port().execute(&call, &context);
    assert_eq!(outcome.status(), ExecutionStatus::Succeeded);
    assert_eq!(outcome.effect(), EffectState::KnownApplied);
    assert_eq!(std::fs::read(&path).unwrap(), b"after\n");

    let (checkpoint, binding, expected_after) = {
        let guard = workspace.lock().unwrap();
        let record = guard.0.captures().next().expect("captured record");
        assert_eq!(guard.0.captures().count(), 1);
        assert_eq!(record.state, CheckpointState::Captured);
        let saved = guard.1.saved.get(&record.checkpoint).unwrap();
        assert_eq!(saved.before.as_deref(), Some(&b"before\n"[..]));
        (
            record.checkpoint.clone(),
            record.binding.clone(),
            record.expected_after.clone(),
        )
    };
    let grant =
        RestoreGrant::new(checkpoint.clone(), binding.clone(), expected_after, 1_000).unwrap();

    std::fs::write(&path, b"external conflict\n").unwrap();
    let conflict = {
        let mut guard = workspace.lock().unwrap();
        let (tracker, port) = &mut *guard;
        tracker.restore(port, &grant, 10)
    };
    assert_eq!(conflict.unwrap_err(), CheckpointError::Conflict);
    assert_eq!(std::fs::read(&path).unwrap(), b"external conflict\n");

    std::fs::write(&path, b"after\n").unwrap();
    let restored = {
        let mut guard = workspace.lock().unwrap();
        let (tracker, port) = &mut *guard;
        let restored = tracker.restore(port, &grant, 11).unwrap();
        assert_eq!(
            tracker.checkpoint(&checkpoint).unwrap().state,
            CheckpointState::Restored
        );
        restored
    };
    assert_eq!(restored.restored, binding.revision);
    assert_eq!(std::fs::read(&path).unwrap(), b"before\n");
}
