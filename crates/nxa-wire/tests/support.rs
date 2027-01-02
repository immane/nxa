#![allow(dead_code)]

use std::time::Duration;

use nxa_core::provider::{ChildCompletion, ChildStatus, ImageInput};
use nxa_core::{
    AgentError, ApprovalId, ApprovalNotice, ApproveCommand, AssistantText, CallCandidate, CallId,
    CancelCommand, CommandReply, CommandResponse, ContextCompactionStrategy,
    ContextReductionMethod, CorrelationData, DenyCommand, EffectState, ErrorCategory, EventPayload,
    Evidence, ExecutionStatus, GetSnapshotCommand, ListSessionsCommand, ModelContextItem,
    ModelRequestPurpose, NormalizedArgs, OutcomeSummary, PersistenceState, RequestId,
    RetryGuidance, RunEvent, RunFinished, RunId, RunLifecycle, RunOutcome, SessionId,
    SessionMetadata, Snapshot, SubmitCommand, ToolCall, ToolFinishedInfo, ToolId, ToolOutcome,
    ToolProgress, ToolStartedInfo, TurnId, Usage, UsageFinality,
};
use nxa_wire::{
    Frame, Limits, Op, ProtocolRange, WireError, WorkspaceInfo, encode_agent_error,
    encode_command_response, encode_snapshot,
};
use serde_json::Value;

pub fn request(id: &str) -> RequestId {
    RequestId::new(id).expect("valid request id")
}

pub fn session() -> SessionId {
    SessionId::new("sess-1").expect("valid session id")
}

pub fn run() -> RunId {
    RunId::new("run-1").expect("valid run id")
}

pub fn turn() -> TurnId {
    TurnId::new("turn-1").expect("valid turn id")
}

pub fn call() -> CallId {
    CallId::new("call-1").expect("valid call id")
}

pub fn approval() -> ApprovalId {
    ApprovalId::new("appr-1").expect("valid approval id")
}

pub fn tool() -> ToolId {
    ToolId::new("host_read", 0).expect("valid tool id")
}

fn error(category: ErrorCategory, message: &str) -> AgentError {
    AgentError::new(category, message, RetryGuidance::DoNotRetry).expect("safe error")
}

fn image() -> ImageInput {
    ImageInput::new(
        "image/png",
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
    )
    .expect("valid image")
}

fn notice() -> ApprovalNotice {
    let mut notice = ApprovalNotice::new(
        approval(),
        call(),
        "run tool host_read",
        "project scope",
        Duration::new(120, 500),
    )
    .expect("valid notice");
    notice.args_preview = Some("{\"path\":\"src\"}".to_owned());
    notice.session_directory = Some("/tmp/project".to_owned());
    notice.run_tool = true;
    notice.validate().expect("valid notice fields");
    notice
}

fn child() -> ChildCompletion {
    ChildCompletion::new(
        run(),
        request("req-child"),
        ChildStatus::Completed,
        "child result".to_owned(),
        false,
    )
    .expect("valid child completion")
    .into_follow_up()
    .with_usage(Usage::new(Some(11), Some(7), UsageFinality::Final).with_cache(Some(3), Some(2)))
}

fn outcome() -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownApplied,
        Evidence::HostObserved,
        "tool output",
        false,
    )
    .expect("valid outcome")
}

pub fn payloads() -> Vec<EventPayload> {
    vec![
        EventPayload::RunStarted {
            request: request("req-run"),
        },
        EventPayload::UserSteered {
            request: request("req-steer"),
            text: "continue".to_owned(),
        },
        EventPayload::ChildDelivered(child()),
        EventPayload::AssistantTextDelta(
            AssistantText::new(turn(), "item-1", "hello").expect("valid fragment"),
        ),
        EventPayload::AssistantReasoningDelta(
            AssistantText::new(turn(), "item-2", "thinking").expect("valid fragment"),
        ),
        EventPayload::ContextReduced {
            method: ContextReductionMethod::SummaryFailed,
            removed_items: 3,
            retained_items: 9,
            item_limit: 16,
            retained_bytes: 4096,
            byte_limit: 8192,
        },
        EventPayload::ModelRequestStarted {
            turn: turn(),
            purpose: ModelRequestPurpose::Summary,
            estimated_input_tokens: Some(900),
            raw_estimated_input_tokens: Some(1800),
            estimate_scale_millis: 500,
            context_window_tokens: Some(16384),
            context_trigger_percent: 65,
            context_target_percent: 10,
            compaction_strategy: ContextCompactionStrategy::Summarize,
            max_output_tokens: Some(2048),
            projected_tool_outputs: 2,
        },
        EventPayload::ModelRequestFinished {
            turn: turn(),
            response_validated: true,
        },
        EventPayload::ModelResponseDiscarded {
            turn: turn(),
            output_limit: None,
            retry: false,
        },
        EventPayload::ToolCallPreview {
            item_key: "item-call".to_owned(),
        },
        EventPayload::ApprovalRequired(notice()),
        EventPayload::ToolStarted(ToolStartedInfo {
            call: call(),
            tool: tool(),
            args_preview: Some("{\"path\":\"src\"}".to_owned()),
        }),
        EventPayload::ToolOutput(
            ToolProgress::new(call(), "working", true).expect("valid progress"),
        ),
        EventPayload::ToolFinished(ToolFinishedInfo {
            call: call(),
            outcome: outcome(),
        }),
        EventPayload::UsageUpdated(
            Usage::new(Some(10), Some(5), UsageFinality::Provisional).with_cache(Some(2), None),
        ),
        EventPayload::RunFinished(
            RunFinished::new(
                RunOutcome::Failed,
                PersistenceState::SaveFailed,
                Some(error(ErrorCategory::StorageFailure, "save failed")),
            )
            .expect("valid terminal record")
            .with_error(error(ErrorCategory::Timeout, "run deadline exceeded")),
        ),
        EventPayload::ModelRequestRetrying {
            turn: turn(),
            attempt: 1,
            max_attempts: 3,
            delay_seconds: 2,
            category: ErrorCategory::Protocol,
        },
    ]
}

pub fn run_events() -> Vec<RunEvent> {
    payloads()
        .into_iter()
        .enumerate()
        .map(|(index, payload)| {
            RunEvent::new(
                session(),
                run(),
                u64::try_from(index).expect("small index"),
                payload,
            )
        })
        .collect()
}

pub fn ops() -> Vec<(&'static str, Op)> {
    vec![
        (
            "session-create",
            Op::SessionCreate {
                model: Some("model-1".to_owned()),
                project_root: Some("/tmp/project".to_owned()),
                helpers: true,
            },
        ),
        (
            "task-session-create",
            Op::TaskSessionCreate {
                model: Some("model-1".to_owned()),
                project_root: Some("/tmp/project".to_owned()),
                helpers: true,
            },
        ),
        (
            "task-inspect-list",
            Op::TaskInspect {
                session: session(),
                action: "list".to_owned(),
                task_id: None,
                stream: None,
                offset: 0,
            },
        ),
        (
            "task-inspect-output",
            Op::TaskInspect {
                session: session(),
                action: "output".to_owned(),
                task_id: Some("task-1".to_owned()),
                stream: Some("stdout".to_owned()),
                offset: 128,
            },
        ),
        (
            "task-inspect-stop",
            Op::TaskInspect {
                session: session(),
                action: "stop".to_owned(),
                task_id: Some("task-1".to_owned()),
                stream: None,
                offset: 0,
            },
        ),
        ("session-close", Op::SessionClose { session: session() }),
        (
            "submit",
            Op::Submit {
                command: SubmitCommand {
                    request: request("req-submit"),
                    session: session(),
                    input: "do the task".to_owned(),
                    images: vec![image()],
                    profile: "default".to_owned(),
                    read_only: true,
                },
                skill: Some("skill-1".to_owned()),
                model: None,
            },
        ),
        (
            "submit-model",
            Op::Submit {
                command: SubmitCommand {
                    request: request("req-submit-model"),
                    session: session(),
                    input: "do the task".to_owned(),
                    images: Vec::new(),
                    profile: "default".to_owned(),
                    read_only: false,
                },
                skill: None,
                model: Some("model-1".to_owned()),
            },
        ),
        (
            "steer",
            Op::Steer {
                session: session(),
                run: run(),
                request: request("req-steer"),
                text: "adjust course".to_owned(),
            },
        ),
        (
            "cancel",
            Op::Cancel(CancelCommand {
                request: request("req-cancel"),
                run: run(),
            }),
        ),
        (
            "approve",
            Op::Approve(ApproveCommand {
                request: request("req-approve"),
                approval: approval(),
                run: run(),
                call: call(),
            }),
        ),
        (
            "approve-session-directory",
            Op::ApproveSessionDirectory(ApproveCommand {
                request: request("req-approve-directory"),
                approval: approval(),
                run: run(),
                call: call(),
            }),
        ),
        (
            "deny",
            Op::Deny(DenyCommand {
                request: request("req-deny"),
                approval: approval(),
                run: run(),
                call: call(),
            }),
        ),
        (
            "snapshot",
            Op::Snapshot(GetSnapshotCommand {
                request: request("req-snapshot"),
                run: run(),
            }),
        ),
        (
            "history-list",
            Op::HistoryList {
                command: ListSessionsCommand::new(request("req-list"), 10).expect("valid list"),
                cursor: Some("42".to_owned()),
            },
        ),
        ("history-restore", Op::HistoryRestore { target: session() }),
        ("history-status", Op::HistoryStatus),
        ("history-import", Op::HistoryImport),
        ("history-delete", Op::HistoryDelete { target: session() }),
        ("diagnostics-status", Op::DiagnosticsStatus),
        ("config-get", Op::ConfigGet),
        ("config-reload", Op::ConfigReload),
        (
            "config-record-use",
            Op::ConfigRecordUse {
                model: "model-1".to_owned(),
            },
        ),
        (
            "config-set-show-reasoning",
            Op::ConfigSetShowReasoning { show: true },
        ),
        ("skills-list", Op::SkillsList),
        (
            "skills-preview",
            Op::SkillsPreview {
                skill: "user:review".to_owned(),
            },
        ),
        (
            "project-complete",
            Op::ProjectComplete {
                prefix: "src/mai".to_owned(),
                limit: 10,
            },
        ),
    ]
}

pub fn frames() -> Vec<(String, Frame)> {
    let mut frames = vec![
        (
            "frame-hello".to_owned(),
            Frame::Hello {
                min: 1,
                max: 1,
                client: "nxa-tui/0.4.0".to_owned(),
            },
        ),
        (
            "frame-ready".to_owned(),
            Frame::Ready {
                protocol: 1,
                server: "nxa-headless/0.4.0".to_owned(),
                capabilities: vec![
                    "sessions".to_owned(),
                    "submit".to_owned(),
                    "history".to_owned(),
                ],
                limits: Limits {
                    max_frame_bytes: 1_048_576,
                    max_pending_requests: 64,
                    max_sessions: 1,
                },
                workspace: Some(WorkspaceInfo {
                    report: None,
                    root: Some("/tmp/project".to_owned()),
                    execution: None,
                }),
            },
        ),
        (
            "frame-ready-legacy".to_owned(),
            Frame::Ready {
                protocol: 1,
                server: "nxa-headless/0.3.0".to_owned(),
                capabilities: vec!["sessions".to_owned(), "history".to_owned()],
                limits: Limits {
                    max_frame_bytes: 1_048_576,
                    max_pending_requests: 64,
                    max_sessions: 1,
                },
                workspace: None,
            },
        ),
        (
            "frame-protocol-error".to_owned(),
            Frame::ProtocolError {
                code: "unsupported-version".to_owned(),
                message: Some("wire revision is unsupported".to_owned()),
                supported: Some(ProtocolRange { min: 1, max: 1 }),
            },
        ),
    ];
    for (name, op) in ops() {
        frames.push((
            format!("request-{name}"),
            Frame::Request {
                id: format!("id-{name}"),
                op,
            },
        ));
    }
    for reply in [
        CommandReply::Accepted,
        CommandReply::Rejected,
        CommandReply::AlreadyFinalized,
        CommandReply::StaleOrUnknownTarget,
        CommandReply::Busy,
    ] {
        frames.push((
            format!("reply-{}", nxa_wire::reply_name(reply)),
            Frame::Reply {
                id: "id-reply".to_owned(),
                reply,
                error: if reply == CommandReply::Rejected {
                    Some(
                        WireError::from_agent_error(&error(
                            ErrorCategory::InvalidInput,
                            "input is invalid",
                        ))
                        .with_code("duplicate-request"),
                    )
                } else {
                    None
                },
                result: if reply == CommandReply::Accepted {
                    Some(serde_json::json!({ "run": "run-1" }))
                } else {
                    None
                },
            },
        ));
    }
    frames.push((
        "reply-accepted-submit-model".to_owned(),
        Frame::Reply {
            id: "id-reply-submit-model".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(serde_json::json!({ "run": "run-1", "model": "model-1" })),
        },
    ));
    for event in run_events() {
        let name = payload_fixture_name(event.payload());
        frames.push((format!("event-{name}"), Frame::Event(event)));
    }
    frames
}

fn payload_fixture_name(payload: &EventPayload) -> &'static str {
    match payload {
        EventPayload::RunStarted { .. } => "run-started",
        EventPayload::UserSteered { .. } => "user-steered",
        EventPayload::ChildDelivered(_) => "child-completion",
        EventPayload::AssistantTextDelta(_) => "assistant-text",
        EventPayload::AssistantReasoningDelta(_) => "assistant-reasoning",
        EventPayload::ContextReduced { .. } => "context-reduced",
        EventPayload::ModelRequestStarted { .. } => "model-request-started",
        EventPayload::ModelRequestFinished { .. } => "model-request-finished",
        EventPayload::ModelResponseDiscarded { .. } => "model-response-discarded",
        EventPayload::ModelRequestRetrying { .. } => "model-request-retrying",
        EventPayload::ToolCallPreview { .. } => "tool-call-preview",
        EventPayload::ApprovalRequired(_) => "approval-required",
        EventPayload::ToolStarted(_) => "tool-started",
        EventPayload::ToolOutput(_) => "tool-output",
        EventPayload::ToolFinished(_) => "tool-finished",
        EventPayload::UsageUpdated(_) => "usage",
        EventPayload::RunFinished(_) => "run-finished",
    }
}

pub fn snapshot() -> Snapshot {
    Snapshot::new(
        session(),
        run(),
        Some(7),
        RunLifecycle::Finalized(RunOutcome::Completed),
        vec![approval()],
        vec![OutcomeSummary {
            call: call(),
            status: ExecutionStatus::Succeeded,
            effect: EffectState::KnownApplied,
            evidence: Evidence::HostObserved,
        }],
        true,
    )
    .expect("valid snapshot")
}

pub fn context_items() -> Vec<ModelContextItem> {
    let tool_call = ToolCall::new(
        run(),
        turn(),
        call(),
        tool(),
        NormalizedArgs::new("{\"path\":\"src\"}").expect("valid args"),
    );
    vec![
        ModelContextItem::user_text("hello").expect("valid user text"),
        ModelContextItem::user_images("look".to_owned(), vec![image()]).expect("valid user image"),
        ModelContextItem::ChildCompletion(child()),
        ModelContextItem::assistant_text_with_reasoning(
            "item-1",
            "answer",
            Some("reasoning".to_owned()),
        )
        .expect("valid assistant text"),
        ModelContextItem::assistant_call_with_reasoning(
            "item-2",
            "provider-ref-1",
            tool_call,
            Some("plan".to_owned()),
        )
        .expect("valid assistant call"),
        ModelContextItem::assistant_denied_call(
            call(),
            CallCandidate::new("item-3", "provider-ref-2", "host_write", "{\"path\":\"x\"}")
                .expect("valid candidate"),
            Some("refused".to_owned()),
        )
        .expect("valid denied call"),
        ModelContextItem::assistant_reasoning("thought".to_owned()).expect("valid reasoning"),
        ModelContextItem::tool_result(call(), "item-4", "provider-ref-3", tool(), outcome())
            .expect("valid tool result"),
    ]
}

pub fn command_response() -> CommandResponse {
    CommandResponse::new(request("req-response"), CommandReply::Accepted, Some(run()))
        .with_error(error(ErrorCategory::Timeout, "deadline exceeded"))
        .with_sessions(vec![SessionMetadata {
            session: session(),
            logical_revision: 42,
        }])
        .with_restored_session(session())
        .with_restored_history(context_items(), 2)
}

pub fn agent_error() -> AgentError {
    let mut correlation = CorrelationData::new();
    correlation
        .push("call", "call-1")
        .expect("safe correlation");
    AgentError::with_correlation(
        ErrorCategory::StorageFailure,
        "session store requires reopening",
        correlation,
        RetryGuidance::DoNotRetry,
    )
    .expect("safe error")
}

pub fn config_snapshot() -> nxa_wire::ConfigSnapshot {
    nxa_wire::ConfigSnapshot {
        models: vec![
            nxa_wire::ConfigModel {
                id: "model-1".to_owned(),
                provider: "provider-1".to_owned(),
                name: "vendor-1".to_owned(),
                context_window_tokens: Some(32768),
                max_output_tokens: Some(2048),
                task_reasoning_effort: Some("low".to_owned()),
            },
            nxa_wire::ConfigModel {
                id: "model-2".to_owned(),
                provider: "provider-2".to_owned(),
                name: "vendor-2".to_owned(),
                context_window_tokens: None,
                max_output_tokens: None,
                task_reasoning_effort: None,
            },
        ],
        providers: vec![
            nxa_wire::ConfigProvider {
                id: "provider-1".to_owned(),
                display_name: "Provider One".to_owned(),
                enabled: true,
            },
            nxa_wire::ConfigProvider {
                id: "provider-2".to_owned(),
                display_name: "Provider Two".to_owned(),
                enabled: false,
            },
        ],
        favourites: vec!["model-1".to_owned()],
        recent: vec!["model-2".to_owned(), "model-1".to_owned()],
        modes: vec![nxa_wire::ConfigMode {
            id: "review".to_owned(),
            label: "Review".to_owned(),
            read_only: true,
        }],
        default_mode: Some("review".to_owned()),
        show_reasoning: true,
        revision: 3,
    }
}

pub fn skill_list() -> nxa_wire::SkillList {
    nxa_wire::SkillList {
        entries: vec![
            nxa_wire::SkillListEntry {
                id: "user:review".to_owned(),
                description: "Review changes".to_owned(),
            },
            nxa_wire::SkillListEntry {
                id: "project:review".to_owned(),
                description: "Project review".to_owned(),
            },
        ],
    }
}

pub fn skill_preview() -> nxa_wire::SkillPreview {
    nxa_wire::SkillPreview {
        title: "Skill preview · user:review".to_owned(),
        text: "Review tests.".to_owned(),
        truncated: false,
    }
}

pub fn project_completion() -> nxa_wire::ProjectCompletion {
    nxa_wire::ProjectCompletion {
        paths: vec!["src/main.rs".to_owned(), "src/lib.rs".to_owned()],
        truncated: true,
    }
}

pub fn fixture_values() -> Vec<(String, Value)> {
    let mut values = frames()
        .into_iter()
        .map(|(name, frame)| (name, nxa_wire::encode(&frame)))
        .collect::<Vec<_>>();
    values.push(("snapshot".to_owned(), encode_snapshot(&snapshot())));
    values.push((
        "command-response".to_owned(),
        encode_command_response(&command_response()),
    ));
    values.push(("agent-error".to_owned(), encode_agent_error(&agent_error())));
    let config = config_snapshot();
    values.push((
        "config-snapshot".to_owned(),
        nxa_wire::encode_config_snapshot(&config),
    ));
    values.push((
        "reply-accepted-config".to_owned(),
        nxa_wire::encode(&Frame::Reply {
            id: "id-config".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(nxa_wire::encode_config_snapshot(&config)),
        }),
    ));
    values.push((
        "reply-accepted-history-restore".to_owned(),
        nxa_wire::encode(&Frame::Reply {
            id: "id-history-restore".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(serde_json::json!({
                "session": session().as_str(),
                "restored": encode_command_response(&command_response()),
            })),
        }),
    ));
    values.push((
        "reply-accepted-history-status".to_owned(),
        nxa_wire::encode(&Frame::Reply {
            id: "id-history-status".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(serde_json::json!({ "legacy_present": true })),
        }),
    ));
    values.push((
        "reply-accepted-diagnostics-status".to_owned(),
        nxa_wire::encode(&Frame::Reply {
            id: "id-diagnostics-status".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(serde_json::json!({ "write_failed": false })),
        }),
    ));
    values.push((
        "reply-accepted-skills-list".to_owned(),
        nxa_wire::encode(&Frame::Reply {
            id: "id-skills-list".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(nxa_wire::encode_skill_list(&skill_list())),
        }),
    ));
    values.push((
        "reply-accepted-skills-preview".to_owned(),
        nxa_wire::encode(&Frame::Reply {
            id: "id-skills-preview".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(nxa_wire::encode_skill_preview(&skill_preview())),
        }),
    ));
    values.push((
        "reply-accepted-project-complete".to_owned(),
        nxa_wire::encode(&Frame::Reply {
            id: "id-project-complete".to_owned(),
            reply: CommandReply::Accepted,
            error: None,
            result: Some(nxa_wire::encode_project_completion(&project_completion())),
        }),
    ));
    values
}
