use std::sync::{Arc, Mutex};
use std::time::Duration;

use nxa_core::{
    ApproveCommand, CommandReply,
    EffectState::{self, KnownApplied, NotStarted},
    EventPayload, Evidence,
    ExecutionStatus::{self, Denied, Succeeded},
    Limits, M0_REVISION, ProviderPort, RequestId, RunEvent, RunOutcome, SessionId, SubmitCommand,
    ToolCall, ToolContext, ToolId, ToolOutcome, ToolSpec,
};
use nxa_fakes::{FakeProvider, candidate, stop_turn, tool_turn};
use nxa_runtime::{Policy, Runtime, RuntimeConfig};
use nxa_tools::checkpoint::{
    CaptureAck, CaptureBinding, CaptureRequest, CheckpointError, CheckpointId, CheckpointPort,
    CheckpointState, CheckpointTracker, CoverageGap, FileRevision, GapKind, RestoreAck,
    RestoreRequest, TrackedMutationPort, tracked_mutation,
};
use serde_json::Value;
use tokio::sync::mpsc;

type Result<T> = std::result::Result<T, CheckpointError>;
const TRACKED_PATH: &str = "tracked.txt";
const BAD_ARGS: &str = r#"{"path":"tracked.txt","content":"bad"}"#;
const GOOD_ARGS: &str = r#"{"path":"tracked.txt","content":"after"}"#;

struct Port {
    current: FileRevision,
    saved: Option<(FileRevision, FileRevision)>,
    bad_ack: bool,
    applies: usize,
}

fn parts(call: &ToolCall) -> Result<(String, String)> {
    let args: Value =
        serde_json::from_str(call.args().as_str()).map_err(|_| CheckpointError::Invalid)?;
    Ok((
        args["path"]
            .as_str()
            .ok_or(CheckpointError::Invalid)?
            .to_owned(),
        args["content"]
            .as_str()
            .ok_or(CheckpointError::Invalid)?
            .to_owned(),
    ))
}

fn denied(message: &'static str) -> ToolOutcome {
    ToolOutcome::new(Denied, NotStarted, Evidence::HostObserved, message, false).unwrap()
}

impl CheckpointPort for Port {
    fn capture(&mut self, request: &CaptureRequest) -> Result<CaptureAck> {
        if request.binding.path != TRACKED_PATH || request.binding.revision != self.current {
            return Err(CheckpointError::Conflict);
        }
        let checkpoint = CheckpointId::new("cp")?;
        self.saved = Some((
            request.binding.revision.clone(),
            request.expected_after.clone(),
        ));
        let mut binding = request.binding.clone();
        if self.bad_ack {
            binding.path = "wrong.txt".into();
        }
        Ok(CaptureAck {
            binding,
            expected_after: request.expected_after.clone(),
            checkpoint,
        })
    }

    fn compare_and_restore(&mut self, _: &RestoreRequest) -> Result<RestoreAck> {
        Err(CheckpointError::Forbidden)
    }
}

impl TrackedMutationPort for Port {
    fn plan(&mut self, call: &ToolCall, ctx: &ToolContext) -> Result<CaptureRequest> {
        let (path, content) = parts(call)?;
        if path != TRACKED_PATH {
            return Err(CheckpointError::Forbidden);
        }
        let session = ctx.session().ok_or(CheckpointError::Forbidden)?;
        let binding = CaptureBinding::new(
            session.as_str(),
            call.run().as_str(),
            call.call().as_str(),
            path,
            self.current.clone(),
        )?;
        Ok(CaptureRequest {
            binding,
            expected_after: FileRevision::Present(content),
        })
    }

    fn compare_and_apply(
        &mut self,
        call: &ToolCall,
        ctx: &ToolContext,
        ack: &CaptureAck,
    ) -> ToolOutcome {
        self.applies += 1;
        if ctx.run() != Some(call.run()) || ctx.check_active().is_err() {
            return denied("not authorized");
        }
        let Ok((path, content)) = parts(call) else {
            return denied("not authorized");
        };
        let saved = (ack.binding.revision.clone(), ack.expected_after.clone());
        if path != TRACKED_PATH
            || path != ack.binding.path
            || ack.binding.revision != self.current
            || self.saved.as_ref() != Some(&saved)
            || ack.expected_after != FileRevision::Present(content)
        {
            return denied("conflict");
        }
        self.current = ack.expected_after.clone();
        ToolOutcome::new(
            Succeeded,
            KnownApplied,
            Evidence::HostObserved,
            "written",
            false,
        )
        .unwrap()
    }
}

async fn run_approved(
    runtime: &Runtime,
    control: &mut mpsc::Receiver<RunEvent>,
    tag: &str,
    expected: (ExecutionStatus, EffectState, &'static str),
) -> RunOutcome {
    let submitted = runtime
        .submit(
            SubmitCommand::new(
                RequestId::new(tag).unwrap(),
                SessionId::new("sess").unwrap(),
                format!("run {tag}"),
                "checkpoint-test",
            )
            .unwrap(),
        )
        .await;
    assert_eq!(submitted.reply(), CommandReply::Accepted);
    let run = submitted.run().cloned().expect("run id");
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut approved = false;
        let mut tool_seen = false;
        loop {
            let Some(event) = control.recv().await else {
                panic!("control closed")
            };
            match event.payload() {
                EventPayload::ApprovalRequired(notice) => {
                    assert!(!approved && !tool_seen, "unexpected approval");
                    // Exact `nxa_permissions::file_scope("tracked.txt")` spelling.
                    assert_eq!(notice.scope_summary, "path:tracked.txt");
                    let cmd = ApproveCommand {
                        request: RequestId::new(format!("a-{tag}")).unwrap(),
                        approval: notice.approval.clone(),
                        run: run.clone(),
                        call: notice.call.clone(),
                    };
                    assert_eq!(runtime.approve(cmd).await.reply(), CommandReply::Accepted);
                    approved = true;
                }
                EventPayload::ToolFinished(info) => {
                    assert!(approved && !tool_seen, "unexpected tool outcome");
                    assert_eq!(info.outcome.status(), expected.0);
                    assert_eq!(info.outcome.effect(), expected.1);
                    assert_eq!(info.outcome.content(), expected.2);
                    tool_seen = true;
                }
                EventPayload::RunFinished(finished) => {
                    assert!(approved && tool_seen, "missing approval or tool outcome");
                    return finished.outcome();
                }
                _ => {}
            }
        }
    })
    .await
    .expect("approved run finishes promptly")
}

#[tokio::test]
async fn registered_tracked_mutation_checks_ack_through_runtime_approval() {
    let before = FileRevision::Present("before".into());
    let after = FileRevision::Present("after".into());
    let workspace = Arc::new(Mutex::new((
        CheckpointTracker::new(),
        Port {
            current: before.clone(),
            saved: None,
            bad_ack: false,
            applies: 0,
        },
    )));
    let id = ToolId::new("host_write", M0_REVISION).unwrap();
    let schema = r#"{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}"#;
    let tool = tracked_mutation(
        ToolSpec::new(id, "tracked write", schema).unwrap(),
        Arc::clone(&workspace),
    );
    let provider: Arc<dyn ProviderPort + Send + Sync> = Arc::new(FakeProvider::new(vec![
        tool_turn(vec![candidate("bad", "r-bad", "host_write", BAD_ARGS)]),
        stop_turn("bad handled"),
        tool_turn(vec![candidate("good", "r-good", "host_write", GOOD_ARGS)]),
        stop_turn("good handled"),
    ]));
    let config = RuntimeConfig {
        limits: Limits::m0_test(),
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let (runtime, mut streams) = Runtime::try_new(config, provider, vec![tool]).unwrap();

    for bad in [true, false] {
        let (tag, expected) = if bad {
            (
                "bad",
                (Denied, NotStarted, "tracked mutation was not admitted"),
            )
        } else {
            ("good", (Succeeded, KnownApplied, "written"))
        };
        workspace.lock().unwrap().1.bad_ack = bad;
        let outcome = run_approved(&runtime, &mut streams.control, tag, expected).await;
        assert_eq!(outcome, RunOutcome::Completed);
        let guard = workspace.lock().unwrap();
        if bad {
            assert_eq!(guard.0.captures().count(), 0);
            assert_eq!(guard.1.applies, 0);
            assert_eq!(guard.1.current, before);
        } else {
            let record = guard.0.captures().next().expect("record");
            assert_eq!(record.binding.path, TRACKED_PATH);
            assert_eq!(record.binding.revision, before);
            assert_eq!(record.expected_after, after);
            assert_eq!(guard.1.saved, Some((before.clone(), after.clone())));
            assert_eq!(
                (guard.1.applies, guard.1.current.clone()),
                (1, after.clone())
            );
        }
    }

    let mut guard = workspace.lock().unwrap();
    assert_eq!(guard.0.captures().count(), 1);
    assert_eq!(
        guard.0.captures().next().unwrap().state,
        CheckpointState::Captured
    );
    guard.0.record_gap("shell", GapKind::ShellWrite).unwrap();
    guard
        .0
        .record_gap("irreversible", GapKind::IrreversibleEffect)
        .unwrap();
    assert_eq!(
        guard.0.gaps(),
        [
            CoverageGap {
                call: "shell".into(),
                kind: GapKind::ShellWrite
            },
            CoverageGap {
                call: "irreversible".into(),
                kind: GapKind::IrreversibleEffect
            },
        ]
        .as_slice()
    );
}
