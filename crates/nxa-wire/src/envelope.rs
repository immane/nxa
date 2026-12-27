//! Revision-1 typed frames.

use nxa_core::{
    AgentError, ApprovalId, ApproveCommand, CallId, CancelCommand, CommandReply, DenyCommand,
    ErrorCategory, GetSnapshotCommand, ListSessionsCommand, RequestId, RetryGuidance, RunEvent,
    RunId, SessionId, SubmitCommand, TurnId,
};
use serde_json::{Map, Value, json};

use crate::event;

/// Maximum request correlation identity length in bytes.
pub const MAX_REQUEST_ID_BYTES: usize = 128;

/// Protocol revision carried by every frame.
pub const WIRE_REVISION: u32 = 1;

/// Hello-advertised compatible protocol range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolRange {
    /// Oldest supported revision.
    pub min: u32,
    /// Newest supported revision.
    pub max: u32,
}

/// Ready-advertised workspace binding. `root` is the child's canonical tools
/// root, or `None` when the child runs without a real workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceInfo {
    /// Canonical tools root, if any.
    pub root: Option<String>,
    /// Execution mode reported by the child (`"local"` or `"container"`).
    /// `None` for older children.
    pub execution: Option<String>,
}

/// Ready-advertised limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum frame length in bytes, including the newline.
    pub max_frame_bytes: u64,
    /// Maximum unanswered requests.
    pub max_pending_requests: u64,
    /// Maximum live sessions.
    pub max_sessions: u64,
}

/// A typed revision-1 frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// Client handshake.
    Hello {
        /// Oldest revision the client accepts.
        min: u32,
        /// Newest revision the client accepts.
        max: u32,
        /// Client identity.
        client: String,
    },
    /// Child handshake response.
    Ready {
        /// Negotiated revision.
        protocol: u32,
        /// Child identity.
        server: String,
        /// Advertised capability names.
        capabilities: Vec<String>,
        /// Advertised limits.
        limits: Limits,
        /// Advertised workspace binding. Omitted by older children.
        workspace: Option<WorkspaceInfo>,
    },
    /// Handshake refusal.
    ProtocolError {
        /// Stable machine-readable code.
        code: String,
        /// Optional static diagnostic.
        message: Option<String>,
        /// Compatible revision range, when one exists.
        supported: Option<ProtocolRange>,
    },
    /// Correlated client operation.
    Request {
        /// Client-chosen correlation identity.
        id: String,
        /// Typed operation.
        op: Op,
    },
    /// Correlated child reply.
    Reply {
        /// Request identity being answered.
        id: String,
        /// Reply outcome.
        reply: CommandReply,
        /// Optional safe diagnostic.
        error: Option<WireError>,
        /// Optional operation result.
        result: Option<Value>,
    },
    /// Run event.
    Event(RunEvent),
}

/// Client operation carried by a request frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Create a session, optionally binding a model, project root, and
    /// read-only Helper collection tools.
    SessionCreate {
        /// Model selection, if any.
        model: Option<String>,
        /// Project root, if any.
        project_root: Option<String>,
        /// Register explicit-collection read-only Helper tools when the same
        /// host conditions as in-process delegation hold. Defaults to false.
        helpers: bool,
    },
    /// Create a session that explicitly requests session-scoped task views.
    /// The fields match [`Op::SessionCreate`]; support requires the child's
    /// `task-views-v1` capability and an eligible live session.
    TaskSessionCreate {
        /// Model selection, if any.
        model: Option<String>,
        /// Project root, if any.
        project_root: Option<String>,
        /// Register explicit-collection read-only Helper tools when eligible.
        helpers: bool,
    },
    /// Close an idle session.
    SessionClose {
        /// Session to close.
        session: SessionId,
    },
    /// Submit a new run.
    Submit {
        /// Core submit command.
        command: SubmitCommand,
        /// Selected skill identity, if any.
        skill: Option<String>,
        /// Per-run model override, if any.
        model: Option<String>,
    },
    /// Stage bounded user text for the active run at its next safe boundary.
    Steer {
        /// Live session that must own the active run.
        session: SessionId,
        /// Exact active run identity.
        run: RunId,
        /// Correlation identity echoed by `user-steered`.
        request: RequestId,
        /// Bounded user steering text.
        text: String,
    },
    /// Cancel a run.
    Cancel(CancelCommand),
    /// Approve a live approval.
    Approve(ApproveCommand),
    /// Approve the runtime-published session directory for one call.
    ApproveSessionDirectory(ApproveCommand),
    /// Deny a live approval.
    Deny(DenyCommand),
    /// Request a bounded snapshot.
    Snapshot(GetSnapshotCommand),
    /// Request a bounded history metadata page.
    HistoryList {
        /// Core list command identity and limit.
        command: ListSessionsCommand,
        /// Opaque page cursor, if any.
        cursor: Option<String>,
    },
    /// Restore one saved session into a new live session with that identity.
    HistoryRestore {
        /// Saved session identity to restore.
        target: SessionId,
    },
    /// Report whether the legacy session file is present beside the history.
    HistoryStatus,
    /// Import legacy sessions.
    HistoryImport,
    /// Delete one selected session.
    HistoryDelete {
        /// Session to delete.
        target: SessionId,
    },
    /// Fetch the child's safe configuration snapshot.
    ConfigGet,
    /// Re-read the child's own provider document after interactive setup.
    ConfigReload,
    /// Record one model as recently used in the child's document.
    ConfigRecordUse {
        /// Model identity to record.
        model: String,
    },
    /// Set the child's reasoning-visibility preference.
    ConfigSetShowReasoning {
        /// Whether reasoning should be revealed.
        show: bool,
    },
    /// Discover the child's bounded local Skill catalog.
    SkillsList,
    /// Read one bounded Skill body from the child's enabled sources.
    SkillsPreview {
        /// Source-qualified Skill identity.
        skill: String,
    },
    /// Report whether the child's runtime diagnostics sink has failed.
    DiagnosticsStatus,
    /// Complete an `@path` prefix beneath the child's workspace root.
    ProjectComplete {
        /// Case-insensitive relative prefix.
        prefix: String,
        /// Requested result limit; the child caps it at its own maximum.
        limit: usize,
    },
    /// Inspect or stop one session-owned background command.
    TaskInspect {
        /// Live session whose task views were explicitly negotiated.
        session: SessionId,
        /// `list`, `stop`, or `output`.
        action: String,
        /// Opaque task identity for `stop` and `output`.
        task_id: Option<String>,
        /// Output stream for `output`: `stdout` (default) or `stderr`.
        stream: Option<String>,
        /// Absolute output byte offset for `output`, defaulting to zero.
        offset: u64,
    },
}

/// Bounded safe command diagnostic carried by a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireError {
    /// Typed failure category.
    pub category: ErrorCategory,
    /// Stable operation-specific code.
    pub code: String,
    /// Optional safe message.
    pub message: Option<String>,
    /// Advisory retry guidance.
    pub retry: RetryGuidance,
}

impl WireError {
    /// Maps the safe fields of a core error into a wire error.
    #[must_use]
    pub fn from_agent_error(error: &AgentError) -> Self {
        Self {
            category: error.category(),
            code: error.category().as_str().to_owned(),
            message: Some(error.message().to_owned()),
            retry: error.retry(),
        }
    }

    /// Replaces the operation-specific code.
    #[must_use]
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = code.into();
        self
    }

    /// Rebuilds a core error from the safe fields when a message is present.
    pub fn to_agent_error(&self) -> Result<AgentError, DecodeError> {
        let message = self
            .message
            .as_deref()
            .filter(|message| !message.is_empty())
            .unwrap_or(&self.code);
        AgentError::new(self.category, message, self.retry)
            .map_err(|_| DecodeError::InvalidField("error"))
    }
}

/// Frame decode failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// A required field is absent.
    MissingField(&'static str),
    /// A present field has the wrong type or value.
    InvalidField(&'static str),
    /// The frame revision is not [`WIRE_REVISION`].
    InvalidVersion,
    /// The frame kind is unknown.
    UnknownKind(String),
    /// The request operation is unknown.
    UnknownOp {
        /// Request identity to correlate an `unsupported` reply.
        id: String,
    },
    /// The reply name is unknown.
    UnknownReply(String),
    /// The event payload type is unknown.
    UnknownPayload(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingField(field) => write!(f, "missing field {field:?}"),
            Self::InvalidField(field) => write!(f, "invalid field {field:?}"),
            Self::InvalidVersion => write!(f, "unsupported wire revision"),
            Self::UnknownKind(kind) => write!(f, "unknown frame kind {kind:?}"),
            Self::UnknownOp { id } => write!(f, "unknown operation for request {id:?}"),
            Self::UnknownReply(reply) => write!(f, "unknown reply {reply:?}"),
            Self::UnknownPayload(payload) => write!(f, "unknown event payload {payload:?}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Encodes one typed frame.
#[must_use]
pub fn encode(frame: &Frame) -> Value {
    match frame {
        Frame::Hello { min, max, client } => {
            let mut map = base("hello");
            map.insert("protocol".to_owned(), json!({ "min": min, "max": max }));
            map.insert("client".to_owned(), json!(client));
            Value::Object(map)
        }
        Frame::Ready {
            protocol,
            server,
            capabilities,
            limits,
            workspace,
        } => {
            let mut map = base("ready");
            map.insert("protocol".to_owned(), json!(protocol));
            map.insert("server".to_owned(), json!(server));
            map.insert("capabilities".to_owned(), json!(capabilities));
            map.insert(
                "limits".to_owned(),
                json!({
                    "max_frame_bytes": limits.max_frame_bytes,
                    "max_pending_requests": limits.max_pending_requests,
                    "max_sessions": limits.max_sessions,
                }),
            );
            if let Some(workspace) = workspace {
                let mut workspace_map = serde_json::Map::new();
                workspace_map.insert("root".to_owned(), json!(workspace.root));
                if let Some(execution) = workspace.execution.as_deref() {
                    workspace_map.insert("execution".to_owned(), json!(execution));
                }
                map.insert("workspace".to_owned(), Value::Object(workspace_map));
            }
            Value::Object(map)
        }
        Frame::ProtocolError {
            code,
            message,
            supported,
        } => {
            let mut map = base("protocol-error");
            map.insert("code".to_owned(), json!(code));
            if let Some(message) = message {
                map.insert("message".to_owned(), json!(message));
            }
            if let Some(supported) = supported {
                map.insert(
                    "supported".to_owned(),
                    json!({ "min": supported.min, "max": supported.max }),
                );
            }
            Value::Object(map)
        }
        Frame::Request { id, op } => {
            let mut map = base("request");
            map.insert("id".to_owned(), json!(id));
            encode_op(op, &mut map);
            Value::Object(map)
        }
        Frame::Reply {
            id,
            reply,
            error,
            result,
        } => {
            let mut map = base("reply");
            map.insert("id".to_owned(), json!(id));
            map.insert("reply".to_owned(), json!(event::reply_name(*reply)));
            if let Some(error) = error {
                map.insert("error".to_owned(), encode_wire_error(error));
            }
            if let Some(result) = result {
                map.insert("result".to_owned(), result.clone());
            }
            Value::Object(map)
        }
        Frame::Event(event) => event::encode_run_event(event),
    }
}

/// Decodes one typed frame.
pub fn decode(map: Map<String, Value>) -> Result<Frame, DecodeError> {
    let version = required_u64(&map, "v")?;
    if version != u64::from(WIRE_REVISION) {
        return Err(DecodeError::InvalidVersion);
    }
    let kind = required_str(&map, "kind")?;
    match kind {
        "hello" => decode_hello(&map),
        "ready" => decode_ready(&map),
        "protocol-error" => decode_protocol_error(&map),
        "request" => decode_request(&map),
        "reply" => decode_reply(&map),
        "event" => Ok(Frame::Event(event::decode_run_event(&map)?)),
        other => Err(DecodeError::UnknownKind(other.to_owned())),
    }
}

fn base(kind: &str) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("v".to_owned(), json!(WIRE_REVISION));
    map.insert("kind".to_owned(), json!(kind));
    map
}

fn decode_hello(map: &Map<String, Value>) -> Result<Frame, DecodeError> {
    let protocol = map
        .get("protocol")
        .and_then(Value::as_object)
        .ok_or(DecodeError::MissingField("protocol"))?;
    let min = required_u32(protocol, "min")?;
    let max = required_u32(protocol, "max")?;
    let client = required_str(map, "client")?.to_owned();
    Ok(Frame::Hello { min, max, client })
}

fn decode_ready(map: &Map<String, Value>) -> Result<Frame, DecodeError> {
    let protocol = required_u32(map, "protocol")?;
    let server = required_str(map, "server")?.to_owned();
    let capabilities = required_string_array(map, "capabilities")?;
    let limits = map
        .get("limits")
        .and_then(Value::as_object)
        .ok_or(DecodeError::MissingField("limits"))?;
    let workspace = match map.get("workspace") {
        None | Some(Value::Null) => None,
        Some(Value::Object(workspace)) => Some(WorkspaceInfo {
            root: optional_str(workspace, "root")?.map(str::to_owned),
            execution: optional_str(workspace, "execution")?.map(str::to_owned),
        }),
        Some(_) => return Err(DecodeError::InvalidField("workspace")),
    };
    Ok(Frame::Ready {
        protocol,
        server,
        capabilities,
        limits: Limits {
            max_frame_bytes: required_u64(limits, "max_frame_bytes")?,
            max_pending_requests: required_u64(limits, "max_pending_requests")?,
            max_sessions: required_u64(limits, "max_sessions")?,
        },
        workspace,
    })
}

fn decode_protocol_error(map: &Map<String, Value>) -> Result<Frame, DecodeError> {
    let code = required_str(map, "code")?.to_owned();
    let message = optional_str(map, "message")?.map(str::to_owned);
    let supported = match map.get("supported") {
        None | Some(Value::Null) => None,
        Some(Value::Object(range)) => Some(ProtocolRange {
            min: required_u32(range, "min")?,
            max: required_u32(range, "max")?,
        }),
        Some(_) => return Err(DecodeError::InvalidField("supported")),
    };
    Ok(Frame::ProtocolError {
        code,
        message,
        supported,
    })
}

fn decode_request(map: &Map<String, Value>) -> Result<Frame, DecodeError> {
    let id = required_str(map, "id")?;
    if id.is_empty() || id.len() > MAX_REQUEST_ID_BYTES {
        return Err(DecodeError::InvalidField("id"));
    }
    let op = decode_op(map, id)?;
    Ok(Frame::Request {
        id: id.to_owned(),
        op,
    })
}

fn decode_reply(map: &Map<String, Value>) -> Result<Frame, DecodeError> {
    let id = required_str(map, "id")?;
    if id.is_empty() || id.len() > MAX_REQUEST_ID_BYTES {
        return Err(DecodeError::InvalidField("id"));
    }
    let reply = event::parse_reply(required_str(map, "reply")?)?;
    let error = match map.get("error") {
        None | Some(Value::Null) => None,
        Some(value) => Some(decode_wire_error(value)?),
    };
    let result = map.get("result").cloned();
    Ok(Frame::Reply {
        id: id.to_owned(),
        reply,
        error,
        result,
    })
}

fn encode_op(op: &Op, map: &mut Map<String, Value>) {
    match op {
        Op::SessionCreate {
            model,
            project_root,
            helpers,
        } => {
            map.insert("op".to_owned(), json!("session.create"));
            if let Some(model) = model {
                map.insert("model".to_owned(), json!(model));
            }
            if let Some(project_root) = project_root {
                map.insert("project_root".to_owned(), json!(project_root));
            }
            if *helpers {
                map.insert("helpers".to_owned(), json!(true));
            }
        }
        Op::TaskSessionCreate {
            model,
            project_root,
            helpers,
        } => {
            map.insert("op".to_owned(), json!("session.create-tasks"));
            if let Some(model) = model {
                map.insert("model".to_owned(), json!(model));
            }
            if let Some(project_root) = project_root {
                map.insert("project_root".to_owned(), json!(project_root));
            }
            if *helpers {
                map.insert("helpers".to_owned(), json!(true));
            }
        }
        Op::SessionClose { session } => {
            map.insert("op".to_owned(), json!("session.close"));
            map.insert("session".to_owned(), json!(session.as_str()));
        }
        Op::Submit {
            command,
            skill,
            model,
        } => {
            map.insert("op".to_owned(), json!("submit"));
            map.insert("request".to_owned(), json!(command.request.as_str()));
            map.insert("session".to_owned(), json!(command.session.as_str()));
            map.insert("input".to_owned(), json!(command.input));
            map.insert("profile".to_owned(), json!(command.profile));
            if !command.images.is_empty() {
                map.insert(
                    "images".to_owned(),
                    Value::Array(
                        command
                            .images
                            .iter()
                            .map(|image| json!({ "mime": image.mime(), "base64": image.base64() }))
                            .collect(),
                    ),
                );
            }
            if command.read_only {
                map.insert("read_only".to_owned(), json!(true));
            }
            if let Some(skill) = skill {
                map.insert("skill".to_owned(), json!(skill));
            }
            if let Some(model) = model {
                map.insert("model".to_owned(), json!(model));
            }
        }
        Op::Steer {
            session,
            run,
            request,
            text,
        } => {
            map.insert("op".to_owned(), json!("steer"));
            map.insert("session".to_owned(), json!(session.as_str()));
            map.insert("run".to_owned(), json!(run.as_str()));
            map.insert("request".to_owned(), json!(request.as_str()));
            map.insert("text".to_owned(), json!(text));
        }
        Op::Cancel(command) => {
            map.insert("op".to_owned(), json!("cancel"));
            map.insert("request".to_owned(), json!(command.request.as_str()));
            map.insert("run".to_owned(), json!(command.run.as_str()));
        }
        Op::Approve(command) => {
            map.insert("op".to_owned(), json!("approve"));
            encode_approve(command, map);
        }
        Op::ApproveSessionDirectory(command) => {
            map.insert("op".to_owned(), json!("approve-session-directory"));
            encode_approve(command, map);
        }
        Op::Deny(command) => {
            map.insert("op".to_owned(), json!("deny"));
            encode_approve_like(
                &command.request,
                &command.run,
                &command.call,
                &command.approval,
                map,
            );
        }
        Op::Snapshot(command) => {
            map.insert("op".to_owned(), json!("snapshot"));
            map.insert("request".to_owned(), json!(command.request.as_str()));
            map.insert("run".to_owned(), json!(command.run.as_str()));
        }
        Op::HistoryList { command, cursor } => {
            map.insert("op".to_owned(), json!("history.list"));
            map.insert("request".to_owned(), json!(command.request.as_str()));
            map.insert("limit".to_owned(), json!(command.limit));
            if let Some(cursor) = cursor {
                map.insert("cursor".to_owned(), json!(cursor));
            }
        }
        Op::HistoryRestore { target } => {
            map.insert("op".to_owned(), json!("history.restore"));
            map.insert("target".to_owned(), json!(target.as_str()));
        }
        Op::HistoryStatus => {
            map.insert("op".to_owned(), json!("history.status"));
        }
        Op::HistoryImport => {
            map.insert("op".to_owned(), json!("history.import"));
        }
        Op::HistoryDelete { target } => {
            map.insert("op".to_owned(), json!("history.delete"));
            map.insert("target".to_owned(), json!(target.as_str()));
        }
        Op::ConfigGet => {
            map.insert("op".to_owned(), json!("config.get"));
        }
        Op::ConfigReload => {
            map.insert("op".to_owned(), json!("config.reload"));
        }
        Op::ConfigRecordUse { model } => {
            map.insert("op".to_owned(), json!("config.record-use"));
            map.insert("model".to_owned(), json!(model));
        }
        Op::ConfigSetShowReasoning { show } => {
            map.insert("op".to_owned(), json!("config.set-show-reasoning"));
            map.insert("show".to_owned(), json!(show));
        }
        Op::SkillsList => {
            map.insert("op".to_owned(), json!("skills.list"));
        }
        Op::SkillsPreview { skill } => {
            map.insert("op".to_owned(), json!("skills.preview"));
            // `id` is reserved for request correlation; the Skill identity
            // travels as `skill`, matching `submit.skill`.
            map.insert("skill".to_owned(), json!(skill));
        }
        Op::DiagnosticsStatus => {
            map.insert("op".to_owned(), json!("diagnostics.status"));
        }
        Op::ProjectComplete { prefix, limit } => {
            map.insert("op".to_owned(), json!("project.complete"));
            map.insert("prefix".to_owned(), json!(prefix));
            map.insert("limit".to_owned(), json!(limit));
        }
        Op::TaskInspect {
            session,
            action,
            task_id,
            stream,
            offset,
        } => {
            map.insert("op".to_owned(), json!("task.inspect"));
            map.insert("session".to_owned(), json!(session.as_str()));
            map.insert("action".to_owned(), json!(action));
            if let Some(task_id) = task_id {
                map.insert("task_id".to_owned(), json!(task_id));
            }
            if let Some(stream) = stream {
                map.insert("stream".to_owned(), json!(stream));
            }
            map.insert("offset".to_owned(), json!(offset));
        }
    }
}

fn encode_approve(command: &ApproveCommand, map: &mut Map<String, Value>) {
    encode_approve_like(
        &command.request,
        &command.run,
        &command.call,
        &command.approval,
        map,
    );
}

fn encode_approve_like(
    request: &RequestId,
    run: &RunId,
    call: &CallId,
    approval: &ApprovalId,
    map: &mut Map<String, Value>,
) {
    map.insert("request".to_owned(), json!(request.as_str()));
    map.insert("run".to_owned(), json!(run.as_str()));
    map.insert("call".to_owned(), json!(call.as_str()));
    map.insert("approval".to_owned(), json!(approval.as_str()));
}

fn decode_op(map: &Map<String, Value>, id: &str) -> Result<Op, DecodeError> {
    let name = required_str(map, "op")?;
    match name {
        "session.create" => Ok(Op::SessionCreate {
            model: optional_str(map, "model")?.map(str::to_owned),
            project_root: optional_str(map, "project_root")?.map(str::to_owned),
            helpers: optional_bool(map, "helpers")?.unwrap_or(false),
        }),
        "session.create-tasks" => Ok(Op::TaskSessionCreate {
            model: optional_str(map, "model")?.map(str::to_owned),
            project_root: optional_str(map, "project_root")?.map(str::to_owned),
            helpers: optional_bool(map, "helpers")?.unwrap_or(false),
        }),
        "session.close" => Ok(Op::SessionClose {
            session: parse_session(map, "session")?,
        }),
        "submit" => Ok(Op::Submit {
            command: decode_submit(map)?,
            skill: optional_str(map, "skill")?.map(str::to_owned),
            model: optional_str(map, "model")?.map(str::to_owned),
        }),
        "steer" => Ok(Op::Steer {
            session: parse_session(map, "session")?,
            run: parse_run(map, "run")?,
            request: parse_request(map, "request")?,
            text: required_str(map, "text")?.to_owned(),
        }),
        "cancel" => Ok(Op::Cancel(CancelCommand {
            request: parse_request(map, "request")?,
            run: parse_run(map, "run")?,
        })),
        "approve" => Ok(Op::Approve(decode_approve(map)?)),
        "approve-session-directory" => Ok(Op::ApproveSessionDirectory(decode_approve(map)?)),
        "deny" => Ok(Op::Deny(DenyCommand {
            request: parse_request(map, "request")?,
            approval: parse_approval(map, "approval")?,
            run: parse_run(map, "run")?,
            call: parse_call(map, "call")?,
        })),
        "snapshot" => Ok(Op::Snapshot(GetSnapshotCommand {
            request: parse_request(map, "request")?,
            run: parse_run(map, "run")?,
        })),
        "history.list" => {
            let request = parse_request(map, "request")?;
            let limit = required_usize(map, "limit")?;
            ListSessionsCommand::new(request.clone(), limit)
                .map_err(|_| DecodeError::InvalidField("limit"))?;
            Ok(Op::HistoryList {
                command: ListSessionsCommand { request, limit },
                cursor: optional_str(map, "cursor")?.map(str::to_owned),
            })
        }
        "history.restore" => Ok(Op::HistoryRestore {
            target: parse_session(map, "target")?,
        }),
        "history.status" => Ok(Op::HistoryStatus),
        "history.import" => Ok(Op::HistoryImport),
        "history.delete" => Ok(Op::HistoryDelete {
            target: parse_session(map, "target")?,
        }),
        "config.get" => Ok(Op::ConfigGet),
        "config.reload" => Ok(Op::ConfigReload),
        "config.record-use" => Ok(Op::ConfigRecordUse {
            model: required_str(map, "model")?.to_owned(),
        }),
        "config.set-show-reasoning" => Ok(Op::ConfigSetShowReasoning {
            show: required_bool(map, "show")?,
        }),
        "skills.list" => Ok(Op::SkillsList),
        "skills.preview" => Ok(Op::SkillsPreview {
            skill: required_str(map, "skill")?.to_owned(),
        }),
        "diagnostics.status" => Ok(Op::DiagnosticsStatus),
        "project.complete" => Ok(Op::ProjectComplete {
            prefix: required_str(map, "prefix")?.to_owned(),
            limit: required_usize(map, "limit")?,
        }),
        "task.inspect" => Ok(Op::TaskInspect {
            session: parse_session(map, "session")?,
            action: required_str(map, "action")?.to_owned(),
            task_id: optional_str(map, "task_id")?.map(str::to_owned),
            stream: optional_str(map, "stream")?.map(str::to_owned),
            offset: optional_u64(map, "offset")?.unwrap_or(0),
        }),
        _ => Err(DecodeError::UnknownOp { id: id.to_owned() }),
    }
}

fn decode_submit(map: &Map<String, Value>) -> Result<SubmitCommand, DecodeError> {
    let request = parse_request(map, "request")?;
    let session = parse_session(map, "session")?;
    let input = required_str(map, "input")?.to_owned();
    let profile = required_str(map, "profile")?.to_owned();
    let images = match map.get("images") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(images)) => images
            .iter()
            .map(|image| {
                let object = image
                    .as_object()
                    .ok_or(DecodeError::InvalidField("images"))?;
                let mime = required_str(object, "mime")?;
                let base64 = required_str(object, "base64")?;
                nxa_core::provider::ImageInput::new(mime, base64)
                    .map_err(|_| DecodeError::InvalidField("images"))
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(DecodeError::InvalidField("images")),
    };
    let read_only = optional_bool(map, "read_only")?.unwrap_or(false);
    let command = SubmitCommand {
        request,
        session,
        input,
        images,
        profile,
        read_only,
    };
    command
        .validate()
        .map_err(|_| DecodeError::InvalidField("submit"))?;
    Ok(command)
}

fn decode_approve(map: &Map<String, Value>) -> Result<ApproveCommand, DecodeError> {
    Ok(ApproveCommand {
        request: parse_request(map, "request")?,
        approval: parse_approval(map, "approval")?,
        run: parse_run(map, "run")?,
        call: parse_call(map, "call")?,
    })
}

fn encode_wire_error(error: &WireError) -> Value {
    let mut value = json!({
        "category": category_name(error.category),
        "code": error.code,
        "retry": retry_name(error.retry),
    });
    if let Some(message) = &error.message {
        value["message"] = json!(message);
    }
    value
}

fn decode_wire_error(value: &Value) -> Result<WireError, DecodeError> {
    let object = value
        .as_object()
        .ok_or(DecodeError::InvalidField("error"))?;
    Ok(WireError {
        category: parse_category(required_str(object, "category")?)?,
        code: required_str(object, "code")?.to_owned(),
        message: optional_str(object, "message")?.map(str::to_owned),
        retry: parse_retry(required_str(object, "retry")?)?,
    })
}

pub(crate) fn category_name(category: ErrorCategory) -> &'static str {
    category.as_str()
}

pub(crate) fn parse_category(name: &str) -> Result<ErrorCategory, DecodeError> {
    match name {
        "invalid-input" | "InvalidInput" => Ok(ErrorCategory::InvalidInput),
        "unsupported-capability" | "UnsupportedCapability" => {
            Ok(ErrorCategory::UnsupportedCapability)
        }
        "authentication" | "Authentication" => Ok(ErrorCategory::Authentication),
        "permission-denied" | "PermissionDenied" => Ok(ErrorCategory::PermissionDenied),
        "rate-limited" | "RateLimited" => Ok(ErrorCategory::RateLimited),
        "protocol" | "Protocol" => Ok(ErrorCategory::Protocol),
        "timeout" | "Timeout" => Ok(ErrorCategory::Timeout),
        "cancelled" | "Cancelled" => Ok(ErrorCategory::Cancelled),
        "resource-limit" | "ResourceLimit" => Ok(ErrorCategory::ResourceLimit),
        "unavailable" | "Unavailable" => Ok(ErrorCategory::Unavailable),
        "tool-failure" | "ToolFailure" => Ok(ErrorCategory::ToolFailure),
        "storage-failure" | "StorageFailure" => Ok(ErrorCategory::StorageFailure),
        "uncertain-outcome" | "UncertainOutcome" => Ok(ErrorCategory::UncertainOutcome),
        "internal" | "Internal" => Ok(ErrorCategory::Internal),
        _ => Err(DecodeError::InvalidField("category")),
    }
}

pub(crate) fn retry_name(retry: RetryGuidance) -> &'static str {
    match retry {
        RetryGuidance::DoNotRetry => "do-not-retry",
        RetryGuidance::RetryAfterBackoff => "retry-after-backoff",
        RetryGuidance::SafeToRetry => "safe-to-retry",
    }
}

pub(crate) fn parse_retry(name: &str) -> Result<RetryGuidance, DecodeError> {
    match name {
        "do-not-retry" | "DoNotRetry" => Ok(RetryGuidance::DoNotRetry),
        "retry-after-backoff" | "RetryAfterBackoff" => Ok(RetryGuidance::RetryAfterBackoff),
        "safe-to-retry" | "SafeToRetry" => Ok(RetryGuidance::SafeToRetry),
        _ => Err(DecodeError::InvalidField("retry")),
    }
}

pub(crate) fn required_str<'a>(
    map: &'a Map<String, Value>,
    field: &'static str,
) -> Result<&'a str, DecodeError> {
    map.get(field)
        .and_then(Value::as_str)
        .ok_or(DecodeError::MissingField(field))
}

pub(crate) fn optional_str<'a>(
    map: &'a Map<String, Value>,
    field: &'static str,
) -> Result<Option<&'a str>, DecodeError> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(DecodeError::InvalidField(field)),
    }
}

pub(crate) fn required_u64(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<u64, DecodeError> {
    map.get(field)
        .and_then(Value::as_u64)
        .ok_or(DecodeError::MissingField(field))
}

pub(crate) fn optional_u64(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<Option<u64>, DecodeError> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or(DecodeError::InvalidField(field)),
    }
}

pub(crate) fn required_u32(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<u32, DecodeError> {
    let value = required_u64(map, field)?;
    u32::try_from(value).map_err(|_| DecodeError::InvalidField(field))
}

pub(crate) fn required_usize(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<usize, DecodeError> {
    let value = required_u64(map, field)?;
    usize::try_from(value).map_err(|_| DecodeError::InvalidField(field))
}

pub(crate) fn optional_bool(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<Option<bool>, DecodeError> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(DecodeError::InvalidField(field)),
    }
}

pub(crate) fn required_bool(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<bool, DecodeError> {
    optional_bool(map, field)?.ok_or(DecodeError::MissingField(field))
}

pub(crate) fn required_string_array(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<Vec<String>, DecodeError> {
    let values = map
        .get(field)
        .and_then(Value::as_array)
        .ok_or(DecodeError::MissingField(field))?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(DecodeError::InvalidField(field))
        })
        .collect()
}

fn parse_session(map: &Map<String, Value>, field: &'static str) -> Result<SessionId, DecodeError> {
    SessionId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_run(map: &Map<String, Value>, field: &'static str) -> Result<RunId, DecodeError> {
    RunId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_request(map: &Map<String, Value>, field: &'static str) -> Result<RequestId, DecodeError> {
    RequestId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_call(map: &Map<String, Value>, field: &'static str) -> Result<CallId, DecodeError> {
    CallId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

fn parse_approval(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<ApprovalId, DecodeError> {
    ApprovalId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}

pub(crate) fn parse_turn(
    map: &Map<String, Value>,
    field: &'static str,
) -> Result<TurnId, DecodeError> {
    TurnId::new(required_str(map, field)?).map_err(|_| DecodeError::InvalidField(field))
}
