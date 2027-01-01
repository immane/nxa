//! Task 26J.3 public callback adapters for an operator-selected trusted peer.
//!
//! The host installs these adapters only through the existing trusted
//! [`crate::Server::set_host_provider`] and [`crate::Server::set_host_tools`]
//! APIs. Configuration is a closed, operator-owned object passed to
//! [`install`]; nothing is read from workspace files, provider configuration or
//! the peer itself. Both core ports are synchronous, so every callback uses the
//! bounded synchronous `Peer::call` boundary. Pull callbacks are explicitly
//! allowed to return `pending` and must return promptly; a stalled or lost
//! callback fails closed without any native provider or tool fallback.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nxa_core::tool::ToolAvailability;
use nxa_core::{
    AgentError, ApprovedScope, BackendState, CallCandidate, ContinuationData, EffectState,
    ErrorCategory, Evidence, ExecutionStatus, FinishReason, ItemKey, Limits, M0_REVISION,
    ModelContextItem, ModelRequest, ProviderCapabilities, ProviderContext, ProviderEvent,
    ProviderPort, RetryGuidance, ToolAccess, ToolCall, ToolContext, ToolId, ToolOutcome, ToolPort,
    ToolRegistration, ToolSpec, TurnFinished, Usage, UsageFinality,
};
use serde_json::{Map, Value, json};

use super::Peer;

const PROVIDER_CAPABILITY: &str = "provider.stream.v1";
const TOOL_CAPABILITY: &str = "tool.invoke.v1";
const BACKEND_CAPABILITY: &str = "backend.execute.v1";

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MIN_TIMEOUT_MS: u64 = 100;
const MAX_TIMEOUT_MS: u64 = 60_000;
const CALLBACK_TIMEOUT: Duration = Duration::from_millis(500);
const CLEANUP_TIMEOUT: Duration = Duration::from_millis(500);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

const MAX_PAYLOAD_BYTES: usize = 512 * 1024;
const MAX_CHUNK_EVENTS: usize = 64;
const MAX_STREAM_EVENTS: usize = 4_096;
const MAX_EVENT_PAYLOAD_BYTES: usize = Limits::MAX_ARG_ASSEMBLY_BYTES + 1_048_576;
const MAX_CONFIG_TOOLS: usize = 32;
const MAX_OPAQUE_ID_LEN: usize = 64;
const MAX_PROVIDER_ID_LEN: usize = 128;
const MAX_MODEL_LEN: usize = 128;
const MAX_BACKEND_LABEL_LEN: usize = 64;
const MAX_TOOL_NAME_LEN: usize = 64;
const PROVIDER_ADAPTER_IDENTITY: &str = "peer-provider-v1";

trait PeerCallbacks: Send + Sync {
    fn has(&self, capability: &str) -> bool;
    fn live(&self) -> bool;
    fn call(&self, capability: &str, payload: Value, timeout: Duration) -> Option<Value>;
}

impl PeerCallbacks for Peer {
    fn has(&self, capability: &str) -> bool {
        Peer::has(self, capability)
    }

    fn live(&self) -> bool {
        Peer::live(self)
    }

    fn call(&self, capability: &str, payload: Value, timeout: Duration) -> Option<Value> {
        Peer::call(self, capability, payload, timeout)
    }
}

#[derive(Clone, Copy)]
enum Capability {
    Tool,
    Backend,
}

impl Capability {
    fn name(self) -> &'static str {
        match self {
            Self::Tool => TOOL_CAPABILITY,
            Self::Backend => BACKEND_CAPABILITY,
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            TOOL_CAPABILITY => Some(Self::Tool),
            BACKEND_CAPABILITY => Some(Self::Backend),
            _ => None,
        }
    }
}

struct ProviderConfig {
    id: String,
    model: String,
    timeout: Duration,
}

struct ToolConfig {
    spec: ToolSpec,
    access: ToolAccess,
    capability: Capability,
}

struct ToolsConfig {
    backend: String,
    timeout: Duration,
    entries: Vec<ToolConfig>,
}

struct ParsedConfig {
    provider: Option<ProviderConfig>,
    tools: Option<ToolsConfig>,
}

/// Installs the configured external provider and/or dynamic tool/backend
/// ports on `server` for the operator-selected trusted `peer`.
///
/// `config` is the closed operator-owned object documented in
/// `docs/tasks/evidence/26j-ports.md`. Unknown keys, missing or implicit tool
/// classifications and unavailable peer capabilities are rejected before any
/// callback can run. Installing an absent section is a no-op; an empty object
/// installs nothing.
pub(super) fn install(
    server: &mut crate::Server,
    peer: Arc<Peer>,
    config: &Value,
) -> Result<(), &'static str> {
    let config = parse_config(config)?;
    if peer.has(super::checkpoint::CAPTURE) || peer.has(super::checkpoint::RESTORE) {
        let tools = config.tools.ok_or("tracked backend requires a tool")?;
        if !peer.has(super::checkpoint::CAPTURE)
            || !peer.has(BACKEND_CAPABILITY)
            || peer.has(TOOL_CAPABILITY)
            || tools.entries.len() != 1
            || config.provider.is_some()
        {
            return Err("tracked backend requires one exclusive write port");
        }
        let tool = tools
            .entries
            .into_iter()
            .next()
            .ok_or("missing write port")?;
        if tool.spec.id().name() != "host_write"
            || tool.access != ToolAccess::Mutation
            || tool.capability.name() != BACKEND_CAPABILITY
        {
            return Err("invalid tracked tool");
        }
        return super::checkpoint::install(server, peer, tools.backend, tool.spec, tools.timeout);
    }
    let callbacks: Arc<dyn PeerCallbacks> = peer;

    if config.provider.is_some() || config.tools.is_some() {
        if !callbacks.live() {
            return Err("peer is not live");
        }
        if config.provider.is_some() && !callbacks.has(PROVIDER_CAPABILITY) {
            return Err("peer provider capability is not granted");
        }
        if let Some(tools) = &config.tools {
            for tool in &tools.entries {
                if !callbacks.has(tool.capability.name()) {
                    return Err("peer tool capability is not granted");
                }
            }
        }
    }

    if let Some(provider) = config.provider {
        let port: Arc<dyn ProviderPort + Send + Sync> = Arc::new(ProviderAdapter {
            peer: Arc::clone(&callbacks),
            timeout: provider.timeout,
        });
        server
            .set_host_provider(provider.id, provider.model, port)
            .map_err(|_| "host provider installation failed")?;
    }

    if let Some(tools) = config.tools {
        let ToolsConfig {
            backend,
            timeout,
            entries,
        } = tools;
        let mut registrations = Vec::with_capacity(entries.len());
        for tool in entries {
            let port: Arc<dyn ToolPort + Send + Sync> = Arc::new(ToolAdapter {
                peer: Arc::clone(&callbacks),
                backend: backend.clone(),
                spec: tool.spec,
                capability: tool.capability.name(),
                timeout,
            });
            registrations.push(ToolRegistration::classified(port, tool.access));
        }
        server
            .set_host_tools(backend, registrations)
            .map_err(|_| "host tool installation failed")?;
    }

    Ok(())
}

fn parse_config(config: &Value) -> Result<ParsedConfig, &'static str> {
    const BAD: &str = "peer port configuration is invalid";
    let root = config.as_object().ok_or(BAD)?;
    if only_allowed_keys(root, &[], &["provider", "tools"]).is_none() {
        return Err(BAD);
    }
    let provider = match root.get("provider") {
        Some(value) => Some(parse_provider_config(value)?),
        None => None,
    };
    let tools = match root.get("tools") {
        Some(value) => Some(parse_tools_config(value)?),
        None => None,
    };
    Ok(ParsedConfig { provider, tools })
}

fn parse_provider_config(value: &Value) -> Result<ProviderConfig, &'static str> {
    const BAD: &str = "peer provider configuration is invalid";
    let object = value.as_object().ok_or(BAD)?;
    if only_allowed_keys(object, &["id", "model"], &["timeout_ms"]).is_none() {
        return Err(BAD);
    }
    let id = object.get("id").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_provider_id(id) {
        return Err("peer provider id is invalid");
    }
    let model = object.get("model").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_model_binding(model) {
        return Err("peer provider model is invalid");
    }
    let timeout = parse_timeout(object.get("timeout_ms"))?;
    Ok(ProviderConfig {
        id: id.to_owned(),
        model: model.to_owned(),
        timeout,
    })
}

fn parse_tools_config(value: &Value) -> Result<ToolsConfig, &'static str> {
    const BAD: &str = "peer tool configuration is invalid";
    let object = value.as_object().ok_or(BAD)?;
    if only_allowed_keys(object, &["backend", "entries"], &["timeout_ms"]).is_none() {
        return Err(BAD);
    }
    let backend = object.get("backend").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_backend_label(backend) {
        return Err("peer tool backend label is invalid");
    }
    let timeout = parse_timeout(object.get("timeout_ms"))?;
    let entries = object.get("entries").and_then(Value::as_array).ok_or(BAD)?;
    if entries.is_empty() || entries.len() > MAX_CONFIG_TOOLS {
        return Err("peer tool entries are invalid");
    }
    let mut parsed = Vec::with_capacity(entries.len());
    let mut seen = HashSet::with_capacity(entries.len());
    for entry in entries {
        let tool = parse_tool_config(entry)?;
        if !seen.insert(tool.spec.id().name().to_owned()) {
            return Err("peer tool ids must be unique");
        }
        parsed.push(tool);
    }
    Ok(ToolsConfig {
        backend: backend.to_owned(),
        timeout,
        entries: parsed,
    })
}

fn parse_tool_config(value: &Value) -> Result<ToolConfig, &'static str> {
    const BAD: &str = "peer tool configuration is invalid";
    let object = value.as_object().ok_or(BAD)?;
    if only_allowed_keys(
        object,
        &["id", "description", "input_schema", "access", "capability"],
        &[],
    )
    .is_none()
    {
        return Err(BAD);
    }
    let id = object.get("id").and_then(Value::as_str).ok_or(BAD)?;
    if !valid_tool_name(id) {
        return Err("peer tool id is invalid");
    }
    let description = object
        .get("description")
        .and_then(Value::as_str)
        .ok_or(BAD)?;
    let schema = object
        .get("input_schema")
        .filter(|value| value.is_object())
        .ok_or(BAD)?;
    let schema_json = serde_json::to_string(schema).map_err(|_| BAD)?;
    let spec = ToolSpec::new(
        ToolId::new(id, M0_REVISION).map_err(|_| BAD)?,
        description,
        schema_json,
    )
    .map_err(|_| BAD)?;
    let access = match object.get("access").and_then(Value::as_str) {
        Some("read") => ToolAccess::Read,
        Some("mutation") => ToolAccess::Mutation,
        Some("process") => ToolAccess::Process,
        _ => return Err("peer tool requires an explicit access classification"),
    };
    let capability = object
        .get("capability")
        .and_then(Value::as_str)
        .and_then(Capability::parse)
        .ok_or("peer tool capability is invalid")?;
    Ok(ToolConfig {
        spec,
        access,
        capability,
    })
}

fn parse_timeout(value: Option<&Value>) -> Result<Duration, &'static str> {
    match value {
        None => Ok(Duration::from_millis(DEFAULT_TIMEOUT_MS)),
        Some(value) => {
            let millis = value.as_u64().ok_or("peer port timeout is invalid")?;
            if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&millis) {
                return Err("peer port timeout is invalid");
            }
            Ok(Duration::from_millis(millis))
        }
    }
}

fn valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_PROVIDER_ID_LEN
        && !id.starts_with('@')
        && !id.chars().any(char::is_control)
}

fn valid_model_binding(model: &str) -> bool {
    !model.is_empty() && model.len() <= MAX_MODEL_LEN && !model.chars().any(char::is_control)
}

fn valid_backend_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= MAX_BACKEND_LABEL_LEN
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TOOL_NAME_LEN
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_opaque_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_OPAQUE_ID_LEN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn action_payload(action: &str, field: &str, value: Value) -> Value {
    let mut payload = Map::with_capacity(2);
    payload.insert("action".to_owned(), Value::String(action.to_owned()));
    payload.insert(field.to_owned(), value);
    Value::Object(payload)
}

fn validate_close(value: &Value, field: &str, expected: &str) -> Result<(), AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &[field, "closed"], &[]).ok_or_else(invalid)?;
    if string_field(object, field)? != expected
        || object.get("closed").and_then(Value::as_bool) != Some(true)
    {
        return Err(invalid());
    }
    Ok(())
}

struct ProviderAdapter {
    peer: Arc<dyn PeerCallbacks>,
    timeout: Duration,
}

enum ProviderPull {
    Pending,
    Chunk {
        events: Vec<ProviderEvent>,
        done: bool,
    },
}

impl ProviderAdapter {
    fn callback(
        &self,
        payload: Value,
        context: &ProviderContext,
        deadline: Instant,
    ) -> Result<Value, AgentError> {
        context.check_active()?;
        if Instant::now() >= deadline {
            return Err(timeout_error());
        }
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(CALLBACK_TIMEOUT);
        let result = request_bounded(
            &self.peer,
            PROVIDER_CAPABILITY,
            payload,
            timeout,
            "peer provider callback is unavailable",
        )?;
        context.check_active()?;
        if !self.peer.live() || !self.peer.has(PROVIDER_CAPABILITY) {
            return Err(unavailable_error("peer provider is unavailable"));
        }
        if Instant::now() >= deadline {
            return Err(timeout_error());
        }
        Ok(result)
    }

    fn run_stream(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: Option<&(dyn Fn(ProviderEvent) + Send + Sync)>,
    ) -> Vec<ProviderEvent> {
        if let Err(error) = context.check_active() {
            return vec![ProviderEvent::Failed(error)];
        }
        if !self.peer.live() || !self.peer.has(PROVIDER_CAPABILITY) {
            return vec![ProviderEvent::Failed(unavailable_error(
                "peer provider is unavailable",
            ))];
        }
        let Some(deadline) = deadline_for(context.deadline(), self.timeout) else {
            return vec![ProviderEvent::Failed(timeout_error())];
        };
        let request = encode_model_request(request);
        let open = match self.callback(
            action_payload("open", "request", request),
            context,
            deadline,
        ) {
            Ok(value) => value,
            Err(error) => return vec![ProviderEvent::Failed(error)],
        };
        let stream = match decode_provider_open(&open) {
            Ok(stream) => stream,
            Err(error) => return vec![ProviderEvent::Failed(error)],
        };
        let outcome = self.pull_stream(&stream, context, deadline, sink);
        let closed = self.close_stream(&stream);
        match (outcome, closed) {
            (Ok(events), Ok(())) => events,
            (Err(error), _) => vec![ProviderEvent::Failed(error)],
            (Ok(_), Err(error)) => vec![ProviderEvent::Failed(error)],
        }
    }

    fn pull_stream(
        &self,
        stream: &str,
        context: &ProviderContext,
        deadline: Instant,
        sink: Option<&(dyn Fn(ProviderEvent) + Send + Sync)>,
    ) -> Result<Vec<ProviderEvent>, AgentError> {
        let mut events = Vec::new();
        let mut payload_bytes = 0usize;
        loop {
            context.check_active()?;
            if Instant::now() >= deadline {
                return Err(timeout_error());
            }
            let result = self.callback(
                action_payload("pull", "stream", Value::String(stream.to_owned())),
                context,
                deadline,
            )?;
            match parse_provider_pull(&result, stream)? {
                ProviderPull::Pending => wait_provider_poll(context, deadline)?,
                ProviderPull::Chunk {
                    events: chunk,
                    done,
                } => {
                    if chunk.is_empty() && !done {
                        wait_provider_poll(context, deadline)?;
                        continue;
                    }
                    let mut terminal = false;
                    for event in chunk {
                        if terminal {
                            return Err(protocol_error(
                                "peer provider stream continues after a terminal event",
                            ));
                        }
                        context.check_active()?;
                        let is_terminal = event.is_terminal();
                        if is_terminal {
                            terminal = true;
                        } else if let Some(sink) = sink
                            && matches!(
                                &event,
                                ProviderEvent::TextDelta { .. }
                                    | ProviderEvent::ReasoningDelta { .. }
                                    | ProviderEvent::ToolCallDelta { .. }
                                    | ProviderEvent::Usage(_)
                                    | ProviderEvent::Retrying { .. }
                            )
                        {
                            sink(event.clone());
                        }
                        payload_bytes =
                            payload_bytes.saturating_add(provider_event_payload_bytes(&event));
                        if payload_bytes > MAX_EVENT_PAYLOAD_BYTES {
                            return Err(limit_error(
                                "peer provider batch exceeds its payload bound",
                            ));
                        }
                        events.push(event);
                        if events.len() > MAX_STREAM_EVENTS {
                            return Err(limit_error("peer provider batch exceeds its event bound"));
                        }
                    }
                    if done {
                        if !terminal {
                            return Err(protocol_error(
                                "peer provider stream ended without a terminal event",
                            ));
                        }
                        return Ok(events);
                    }
                    if terminal {
                        return Err(protocol_error(
                            "peer provider terminal event precedes stream completion",
                        ));
                    }
                }
            }
        }
    }

    fn close_stream(&self, stream: &str) -> Result<(), AgentError> {
        let result = request_bounded(
            &self.peer,
            PROVIDER_CAPABILITY,
            action_payload("close", "stream", Value::String(stream.to_owned())),
            CLEANUP_TIMEOUT,
            "peer provider close did not complete",
        )?;
        validate_close(&result, "stream", stream)
    }
}

impl ProviderPort for ProviderAdapter {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            text: true,
            streaming: true,
            tool_calls: true,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }

    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        self.run_stream(request, context, None)
    }

    fn stream_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        self.run_stream(request, context, Some(sink))
    }

    fn supports_incremental_streaming(&self) -> bool {
        true
    }

    fn adapter_identity(&self) -> &str {
        PROVIDER_ADAPTER_IDENTITY
    }
}

struct ToolAdapter {
    peer: Arc<dyn PeerCallbacks>,
    backend: String,
    spec: ToolSpec,
    capability: &'static str,
    timeout: Duration,
}

enum ToolPull {
    Pending,
    Outcome(Value),
}

impl ToolAdapter {
    fn available(&self) -> bool {
        self.peer.live() && self.peer.has(self.capability)
    }

    fn callback(
        &self,
        payload: Value,
        context: &ToolContext,
        deadline: Instant,
    ) -> Result<Value, AgentError> {
        context.check_active()?;
        if Instant::now() >= deadline {
            return Err(timeout_error());
        }
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(CALLBACK_TIMEOUT);
        let result = request_bounded(
            &self.peer,
            self.capability,
            payload,
            timeout,
            "peer tool callback is unavailable",
        )?;
        context.check_active()?;
        if !self.peer.live() || !self.peer.has(self.capability) {
            return Err(unavailable_error("peer tool is unavailable"));
        }
        if Instant::now() >= deadline {
            return Err(timeout_error());
        }
        Ok(result)
    }

    fn run_call(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        if call.tool() != self.spec.id() {
            return tool_denied("peer tool identity does not match its registration");
        }
        if let Err(error) = context.check_active() {
            return tool_before_dispatch(error);
        }
        if !self.available() {
            return tool_denied("peer tool is unavailable");
        }
        let Some(deadline) = deadline_for(context.deadline(), self.timeout) else {
            return tool_before_dispatch(timeout_error());
        };
        let remaining_ms = match remaining_millis(deadline) {
            Ok(millis) => millis,
            Err(error) => return tool_before_dispatch(error),
        };
        let open = json!({
            "action": "open",
            "backend": self.backend.as_str(),
            "tool": self.spec.id().name(),
            "revision": self.spec.id().revision(),
            "call": encode_tool_call(call),
            "scope": context.scope().as_str(),
            "output_budget_bytes": context.output_budget_bytes() as u64,
            "timeout_ms": remaining_ms,
        });
        if let Err(error) = ensure_payload_bound(&open) {
            return tool_before_dispatch(error);
        }
        let open = match self.callback(open, context, deadline) {
            Ok(value) => value,
            Err(error) => return tool_after_dispatch(error),
        };
        let handle = match decode_tool_handle(&open) {
            Ok(handle) => handle,
            Err(error) => return tool_after_dispatch(error),
        };
        let outcome = match self.poll_tool(&handle, context, deadline) {
            Ok(outcome) => outcome,
            Err(error) => {
                let _ = self.close_handle(&handle);
                return tool_after_dispatch(error);
            }
        };
        if let Err(error) = self.close_handle(&handle) {
            return tool_after_dispatch(error);
        }
        if let Err(error) = context.check_active() {
            return tool_after_dispatch(error);
        }
        if Instant::now() >= deadline {
            return tool_after_dispatch(timeout_error());
        }
        if !self.available() {
            return tool_after_dispatch(unavailable_error("peer tool is unavailable"));
        }
        outcome
    }

    fn poll_tool(
        &self,
        handle: &str,
        context: &ToolContext,
        deadline: Instant,
    ) -> Result<ToolOutcome, AgentError> {
        loop {
            context.check_active()?;
            if Instant::now() >= deadline {
                return Err(timeout_error());
            }
            let result = self.callback(
                action_payload("pull", "handle", Value::String(handle.to_owned())),
                context,
                deadline,
            )?;
            match parse_tool_pull(result, handle)? {
                ToolPull::Pending => wait_tool_poll(context, deadline)?,
                ToolPull::Outcome(value) => {
                    return decode_tool_outcome(&value, &self.spec, context.output_budget_bytes());
                }
            }
        }
    }

    fn close_handle(&self, handle: &str) -> Result<(), AgentError> {
        let result = request_bounded(
            &self.peer,
            self.capability,
            action_payload("close", "handle", Value::String(handle.to_owned())),
            CLEANUP_TIMEOUT,
            "peer tool close did not complete",
        )?;
        validate_close(&result, "handle", handle)
    }
}

impl ToolPort for ToolAdapter {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn bind_dispatch_scope(&self, scope: ApprovedScope) -> Option<ApprovedScope> {
        self.available().then_some(scope)
    }

    fn approval_preview(&self, _call: &ToolCall) -> Result<Option<String>, AgentError> {
        Ok(None)
    }

    fn allows_run_approval(&self) -> bool {
        false
    }

    fn availability(&self) -> ToolAvailability {
        if self.available() {
            ToolAvailability::Revocable
        } else {
            ToolAvailability::Revoked
        }
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        self.run_call(call, context)
    }

    fn backend_state(&self) -> BackendState {
        if self.available() {
            BackendState::Ready
        } else {
            BackendState::Unavailable
        }
    }
}

fn request_bounded(
    peer: &Arc<dyn PeerCallbacks>,
    capability: &str,
    payload: Value,
    timeout: Duration,
    unavailable: &'static str,
) -> Result<Value, AgentError> {
    if !peer.live() || !peer.has(capability) {
        return Err(unavailable_error(unavailable));
    }
    if timeout.is_zero() {
        return Err(timeout_error());
    }
    ensure_payload_bound(&payload)?;
    let Some(result) = peer.call(capability, payload, timeout) else {
        return Err(unavailable_error(unavailable));
    };
    ensure_payload_bound(&result)?;
    Ok(result)
}

fn ensure_payload_bound(value: &Value) -> Result<(), AgentError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| protocol_error("peer callback payload is invalid"))?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(limit_error("peer callback payload exceeds its size bound"));
    }
    Ok(())
}

fn deadline_for(deadline: Option<Instant>, timeout: Duration) -> Option<Instant> {
    let configured = Instant::now().checked_add(timeout)?;
    Some(deadline.map_or(configured, |deadline| deadline.min(configured)))
}

fn remaining_millis(deadline: Instant) -> Result<u64, AgentError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(timeout_error());
    }
    let millis = deadline.saturating_duration_since(now).as_millis();
    Ok(u64::try_from(millis).unwrap_or(u64::MAX).max(1))
}

fn wait_provider_poll(context: &ProviderContext, deadline: Instant) -> Result<(), AgentError> {
    context.check_active()?;
    wait_poll_deadline(deadline)
}

fn wait_tool_poll(context: &ToolContext, deadline: Instant) -> Result<(), AgentError> {
    context.check_active()?;
    wait_poll_deadline(deadline)
}

fn wait_poll_deadline(deadline: Instant) -> Result<(), AgentError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(timeout_error());
    }
    std::thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(now)));
    if Instant::now() >= deadline {
        return Err(timeout_error());
    }
    Ok(())
}

fn decode_provider_open(value: &Value) -> Result<String, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["stream"], &[]).ok_or_else(invalid)?;
    let stream = string_field(object, "stream")?;
    if !valid_opaque_id(stream) {
        return Err(invalid());
    }
    Ok(stream.to_owned())
}

fn parse_provider_pull(value: &Value, stream: &str) -> Result<ProviderPull, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    if object.contains_key("pending") {
        only_allowed_keys(object, &["stream", "pending"], &[]).ok_or_else(invalid)?;
        if string_field(object, "stream")? != stream
            || object.get("pending").and_then(Value::as_bool) != Some(true)
        {
            return Err(invalid());
        }
        return Ok(ProviderPull::Pending);
    }
    only_allowed_keys(object, &["stream", "events", "done"], &[]).ok_or_else(invalid)?;
    if string_field(object, "stream")? != stream {
        return Err(invalid());
    }
    let done = object
        .get("done")
        .and_then(Value::as_bool)
        .ok_or_else(invalid)?;
    let events = object
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if events.len() > MAX_CHUNK_EVENTS {
        return Err(limit_error("peer provider chunk exceeds its event bound"));
    }
    let mut parsed = Vec::with_capacity(events.len());
    for event in events {
        parsed.push(decode_provider_event(event)?);
    }
    Ok(ProviderPull::Chunk {
        events: parsed,
        done,
    })
}

fn decode_provider_event(value: &Value) -> Result<ProviderEvent, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    match string_field(object, "type")? {
        "text_delta" => {
            only_allowed_keys(object, &["type", "item_key", "text"], &[]).ok_or_else(invalid)?;
            let item_key = string_field(object, "item_key")?;
            ItemKey::new(item_key).map_err(|_| invalid())?;
            let text = string_field(object, "text")?;
            if text.len() > Limits::M0_TEST_TOOL_OUTPUT_BYTES {
                return Err(limit_error("peer provider event exceeds its byte bound"));
            }
            Ok(ProviderEvent::TextDelta {
                item_key: item_key.to_owned(),
                text: text.to_owned(),
            })
        }
        "reasoning_delta" => {
            only_allowed_keys(object, &["type", "text"], &[]).ok_or_else(invalid)?;
            let text = string_field(object, "text")?;
            if text.len() > Limits::M0_TEST_TOOL_OUTPUT_BYTES {
                return Err(limit_error("peer provider event exceeds its byte bound"));
            }
            Ok(ProviderEvent::ReasoningDelta {
                text: text.to_owned(),
            })
        }
        "tool_call_delta" => {
            only_allowed_keys(object, &["type", "item_key", "assembled_bytes"], &[])
                .ok_or_else(invalid)?;
            let item_key = string_field(object, "item_key")?;
            ItemKey::new(item_key).map_err(|_| invalid())?;
            let assembled = u64_field(object, "assembled_bytes")?;
            if assembled > Limits::MAX_ARG_ASSEMBLY_BYTES as u64 {
                return Err(limit_error("peer provider tool progress exceeds its bound"));
            }
            Ok(ProviderEvent::ToolCallDelta {
                item_key: item_key.to_owned(),
                assembled_bytes: assembled as usize,
            })
        }
        "tool_call_ready" => {
            only_allowed_keys(
                object,
                &[
                    "type",
                    "item_key",
                    "provider_ref",
                    "tool_name",
                    "arguments_json",
                ],
                &[],
            )
            .ok_or_else(invalid)?;
            let candidate = CallCandidate::new(
                string_field(object, "item_key")?,
                string_field(object, "provider_ref")?,
                string_field(object, "tool_name")?,
                string_field(object, "arguments_json")?,
            )
            .map_err(|_| invalid())?;
            Ok(ProviderEvent::ToolCallReady(candidate))
        }
        "usage" => {
            only_allowed_keys(object, &["type", "usage"], &[]).ok_or_else(invalid)?;
            let usage = decode_usage(object.get("usage").ok_or_else(invalid)?)?;
            Ok(ProviderEvent::Usage(usage))
        }
        "retrying" => {
            only_allowed_keys(
                object,
                &[
                    "type",
                    "attempt",
                    "max_attempts",
                    "delay_seconds",
                    "category",
                ],
                &[],
            )
            .ok_or_else(invalid)?;
            let attempt = u32::try_from(u64_field(object, "attempt")?).map_err(|_| invalid())?;
            let max_attempts =
                u32::try_from(u64_field(object, "max_attempts")?).map_err(|_| invalid())?;
            let delay_seconds = u64_field(object, "delay_seconds")?;
            if attempt == 0 || max_attempts < attempt || max_attempts > 64 || delay_seconds > 3_600
            {
                return Err(invalid());
            }
            let category =
                parse_error_category(string_field(object, "category")?).ok_or_else(invalid)?;
            Ok(ProviderEvent::Retrying {
                attempt,
                max_attempts,
                delay_seconds,
                category,
            })
        }
        "turn_finished" => {
            only_allowed_keys(object, &["type", "reason", "usage"], &["continuation"])
                .ok_or_else(invalid)?;
            let reason =
                parse_finish_reason(string_field(object, "reason")?).ok_or_else(invalid)?;
            let usage = decode_usage(object.get("usage").ok_or_else(invalid)?)?;
            let continuation = match object.get("continuation") {
                None | Some(Value::Null) => None,
                Some(value) => Some(decode_continuation(value)?),
            };
            let finished =
                TurnFinished::try_new(reason, usage, continuation).map_err(|_| invalid())?;
            Ok(ProviderEvent::TurnFinished(finished))
        }
        "failed" => {
            only_allowed_keys(object, &["type", "error"], &[]).ok_or_else(invalid)?;
            let error = decode_provider_error(object.get("error").ok_or_else(invalid)?)?;
            Ok(ProviderEvent::Failed(error))
        }
        _ => Err(invalid()),
    }
}

fn decode_usage(value: &Value) -> Result<Usage, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(
        object,
        &[
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_write_input_tokens",
            "finality",
        ],
        &[],
    )
    .ok_or_else(invalid)?;
    let finality = match string_field(object, "finality")? {
        "provisional" => UsageFinality::Provisional,
        "final" => UsageFinality::Final,
        _ => return Err(invalid()),
    };
    Ok(Usage::new(
        nullable_u64_field(object, "input_tokens")?,
        nullable_u64_field(object, "output_tokens")?,
        finality,
    )
    .with_cache(
        nullable_u64_field(object, "cache_read_input_tokens")?,
        nullable_u64_field(object, "cache_write_input_tokens")?,
    ))
}

fn decode_continuation(value: &Value) -> Result<ContinuationData, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["adapter", "scope", "bytes_hex"], &[]).ok_or_else(invalid)?;
    let adapter = string_field(object, "adapter")?;
    let scope = string_field(object, "scope")?;
    let bytes_hex = string_field(object, "bytes_hex")?;
    if bytes_hex.len() > nxa_core::MAX_CONTINUATION_BYTES.saturating_mul(2) {
        return Err(limit_error("peer provider continuation exceeds its bound"));
    }
    let bytes = hex_decode(bytes_hex).ok_or_else(invalid)?;
    ContinuationData::new(adapter, scope, bytes).map_err(|_| invalid())
}

fn decode_provider_error(value: &Value) -> Result<AgentError, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["category", "retry", "message"], &[]).ok_or_else(invalid)?;
    let category = parse_error_category(string_field(object, "category")?).ok_or_else(invalid)?;
    let retry = parse_retry_guidance(string_field(object, "retry")?).ok_or_else(invalid)?;
    let message = string_field(object, "message")?;
    AgentError::new(category, message, retry).map_err(|_| invalid())
}

fn decode_tool_handle(value: &Value) -> Result<String, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["handle"], &[]).ok_or_else(invalid)?;
    let handle = string_field(object, "handle")?;
    if !valid_opaque_id(handle) {
        return Err(invalid());
    }
    Ok(handle.to_owned())
}

fn parse_tool_pull(value: Value, handle: &str) -> Result<ToolPull, AgentError> {
    let mut object = match value {
        Value::Object(object) => object,
        _ => return Err(invalid()),
    };
    if object.contains_key("pending") {
        only_allowed_keys(&object, &["handle", "pending"], &[]).ok_or_else(invalid)?;
        if string_field(&object, "handle")? != handle
            || object.get("pending").and_then(Value::as_bool) != Some(true)
        {
            return Err(invalid());
        }
        return Ok(ToolPull::Pending);
    }
    only_allowed_keys(&object, &["handle", "outcome"], &[]).ok_or_else(invalid)?;
    if string_field(&object, "handle")? != handle {
        return Err(invalid());
    }
    let outcome = object.remove("outcome").ok_or_else(invalid)?;
    Ok(ToolPull::Outcome(outcome))
}

fn decode_tool_outcome(
    value: &Value,
    spec: &ToolSpec,
    budget: usize,
) -> Result<ToolOutcome, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(
        object,
        &[
            "tool",
            "revision",
            "status",
            "effect",
            "content",
            "truncated",
        ],
        &[],
    )
    .ok_or_else(invalid)?;
    if string_field(object, "tool")? != spec.id().name() {
        return Err(invalid());
    }
    if u64_field(object, "revision")? != u64::from(spec.id().revision()) {
        return Err(invalid());
    }
    let status = parse_execution_status(string_field(object, "status")?).ok_or_else(invalid)?;
    let effect = parse_effect_state(string_field(object, "effect")?).ok_or_else(invalid)?;
    let content = string_field(object, "content")?;
    let truncated = object
        .get("truncated")
        .and_then(Value::as_bool)
        .ok_or_else(invalid)?;
    let outcome = ToolOutcome::new(status, effect, Evidence::PluginReported, content, truncated)
        .map_err(|_| invalid())?;
    outcome.enforce_budget(budget).map_err(|_| invalid())
}

fn only_allowed_keys(
    object: &Map<String, Value>,
    required: &[&str],
    optional: &[&str],
) -> Option<()> {
    for key in object.keys() {
        if !required.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
            return None;
        }
    }
    for key in required {
        if !object.contains_key(*key) {
            return None;
        }
    }
    Some(())
}

fn string_field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, AgentError> {
    object.get(key).and_then(Value::as_str).ok_or_else(invalid)
}

fn u64_field(object: &Map<String, Value>, key: &str) -> Result<u64, AgentError> {
    object.get(key).and_then(Value::as_u64).ok_or_else(invalid)
}

fn nullable_u64_field(object: &Map<String, Value>, key: &str) -> Result<Option<u64>, AgentError> {
    match object.get(key) {
        Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(invalid),
        None => Err(invalid()),
    }
}

fn encode_model_request(request: &ModelRequest) -> Value {
    let mut payload = json!({
        "run": request.run().as_str(),
        "turn": request.turn().as_str(),
        "session": request.session().map(|session| session.as_str()),
        "profile": request.profile(),
        "output_budget_bytes": request.output_budget_bytes() as u64,
        "max_output_tokens": request.max_output_tokens(),
        "reasoning_effort": request.reasoning_effort().map(|effort| effort.as_str()),
        "instructions": {
            "agent": request.instructions().agent(),
            "environment": request.instructions().environment(),
        },
        "context_note": request.context_note(),
    });
    // Move pre-encoded subtrees into the payload instead of serializing them again.
    payload["enabled_tools"] = request.enabled_tools().iter().map(encode_tool_id).collect();
    payload["tool_definitions"] = request
        .tool_definitions()
        .iter()
        .map(|spec| {
            json!({
                "name": spec.id().name(),
                "revision": spec.id().revision(),
                "description": spec.description(),
                "schema": spec.input_schema_json(),
            })
        })
        .collect();
    payload["conversation"] = request
        .conversation()
        .iter()
        .map(encode_context_item)
        .collect();
    payload["continuation"] = request
        .continuation()
        .map_or(Value::Null, encode_continuation);
    payload
}

fn encode_context_item(item: &ModelContextItem) -> Value {
    match item {
        ModelContextItem::UserText(text) => {
            json!({"type": "user_text", "text": text.as_str()})
        }
        ModelContextItem::UserImage { text, images } => {
            let mut item = json!({
                "type": "user_image",
                "text": text.as_ref().map(|text| text.as_str()),
            });
            item["images"] = images
                .iter()
                .map(|image| json!({"mime": image.mime(), "base64": image.base64()}))
                .collect();
            item
        }
        ModelContextItem::ChildCompletion(result) => {
            json!({
                "type": "child_completion",
                "parent": result.parent().as_str(),
                "job": result.job().as_str(),
                "status": result.status().as_str(),
                "text": result.text(),
                "truncated": result.truncated(),
                "follow_up": result.is_follow_up(),
                "usage": result.usage().map(encode_usage),
            })
        }
        ModelContextItem::AssistantText {
            item_key,
            text,
            reasoning,
        } => {
            json!({
                "type": "assistant_text",
                "item_key": item_key.as_str(),
                "text": text.as_str(),
                "reasoning": reasoning,
            })
        }
        ModelContextItem::AssistantCall {
            item_key,
            provider_ref,
            call,
            reasoning,
        } => {
            json!({
                "type": "assistant_call",
                "item_key": item_key.as_str(),
                "provider_ref": provider_ref.as_str(),
                "call": encode_tool_call(call),
                "reasoning": reasoning,
            })
        }
        ModelContextItem::AssistantDeniedCall {
            call,
            candidate,
            reasoning,
        } => {
            json!({
                "type": "assistant_denied_call",
                "call": call.as_str(),
                "candidate": {
                    "item_key": candidate.item_key(),
                    "provider_ref": candidate.provider_ref(),
                    "tool": candidate.tool_name(),
                    "arguments_json": candidate.arguments_json(),
                },
                "reasoning": reasoning,
            })
        }
        ModelContextItem::AssistantReasoning { reasoning } => {
            json!({"type": "assistant_reasoning", "reasoning": reasoning})
        }
        ModelContextItem::ToolResult {
            call,
            item_key,
            provider_ref,
            tool,
            outcome,
        } => {
            json!({
                "type": "tool_result",
                "call": call.as_str(),
                "item_key": item_key.as_str(),
                "provider_ref": provider_ref.as_str(),
                "tool": encode_tool_id(tool),
                "outcome": encode_outcome(outcome),
            })
        }
    }
}

fn encode_tool_call(call: &ToolCall) -> Value {
    json!({
        "run": call.run().as_str(),
        "turn": call.turn().as_str(),
        "call": call.call().as_str(),
        "tool": encode_tool_id(call.tool()),
        "arguments_json": call.args().as_str(),
    })
}

fn encode_tool_id(tool: &ToolId) -> Value {
    json!({"name": tool.name(), "revision": tool.revision()})
}

fn encode_outcome(outcome: &ToolOutcome) -> Value {
    json!({
        "status": execution_status_name(outcome.status()),
        "effect": effect_state_name(outcome.effect()),
        "evidence": evidence_name(outcome.evidence()),
        "content": outcome.content(),
        "truncated": outcome.is_truncated(),
    })
}

fn encode_usage(usage: Usage) -> Value {
    let finality = match usage.finality() {
        UsageFinality::Provisional => "provisional",
        UsageFinality::Final => "final",
    };
    json!({
        "input_tokens": usage.input_tokens(),
        "output_tokens": usage.output_tokens(),
        "cache_read_input_tokens": usage.cache_read_input_tokens(),
        "cache_write_input_tokens": usage.cache_write_input_tokens(),
        "finality": finality,
    })
}

fn encode_continuation(continuation: &ContinuationData) -> Value {
    json!({
        "adapter": continuation.adapter(),
        "scope": continuation.scope(),
        "bytes_hex": hex_encode(continuation.bytes()),
    })
}

fn provider_event_payload_bytes(event: &ProviderEvent) -> usize {
    match event {
        ProviderEvent::TextDelta { item_key, text } => item_key.len().saturating_add(text.len()),
        ProviderEvent::ReasoningDelta { text } => text.len(),
        ProviderEvent::ToolCallDelta { item_key, .. } => item_key.len(),
        ProviderEvent::ToolCallReady(candidate) => candidate
            .item_key()
            .len()
            .saturating_add(candidate.provider_ref().len())
            .saturating_add(candidate.tool_name().len())
            .saturating_add(candidate.arguments_json().len()),
        ProviderEvent::Usage(_) | ProviderEvent::Retrying { .. } => 0,
        ProviderEvent::TurnFinished(finished) => {
            finished.continuation().map_or(0, |continuation| {
                continuation
                    .adapter()
                    .len()
                    .saturating_add(continuation.scope().len())
                    .saturating_add(continuation.bytes().len())
            })
        }
        ProviderEvent::Failed(error) => error.message().len().saturating_add(
            error
                .correlation()
                .iter()
                .fold(0usize, |total, (key, value)| {
                    total.saturating_add(key.len()).saturating_add(value.len())
                }),
        ),
    }
}

fn execution_status_name(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Succeeded => "succeeded",
        ExecutionStatus::Failed => "failed",
        ExecutionStatus::Denied => "denied",
        ExecutionStatus::Cancelled => "cancelled",
        ExecutionStatus::TimedOut => "timed_out",
        ExecutionStatus::Interrupted => "interrupted",
    }
}

fn parse_execution_status(value: &str) -> Option<ExecutionStatus> {
    match value {
        "succeeded" => Some(ExecutionStatus::Succeeded),
        "failed" => Some(ExecutionStatus::Failed),
        "denied" => Some(ExecutionStatus::Denied),
        "cancelled" => Some(ExecutionStatus::Cancelled),
        "timed_out" => Some(ExecutionStatus::TimedOut),
        "interrupted" => Some(ExecutionStatus::Interrupted),
        _ => None,
    }
}

fn effect_state_name(effect: EffectState) -> &'static str {
    match effect {
        EffectState::NotStarted => "not_started",
        EffectState::KnownNotApplied => "known_not_applied",
        EffectState::KnownApplied => "known_applied",
        EffectState::Unknown => "unknown",
    }
}

fn parse_effect_state(value: &str) -> Option<EffectState> {
    match value {
        "not_started" => Some(EffectState::NotStarted),
        "known_not_applied" => Some(EffectState::KnownNotApplied),
        "known_applied" => Some(EffectState::KnownApplied),
        "unknown" => Some(EffectState::Unknown),
        _ => None,
    }
}

fn evidence_name(evidence: Evidence) -> &'static str {
    match evidence {
        Evidence::HostObserved => "host_observed",
        Evidence::PluginReported => "plugin_reported",
        Evidence::Uncertain => "uncertain",
    }
}

fn parse_finish_reason(value: &str) -> Option<FinishReason> {
    match value {
        "stop" => Some(FinishReason::Stop),
        "tool_calls" => Some(FinishReason::ToolCalls),
        "output_limit" => Some(FinishReason::OutputLimit),
        "refusal" => Some(FinishReason::Refusal),
        "incomplete" => Some(FinishReason::Incomplete),
        _ => None,
    }
}

fn parse_error_category(value: &str) -> Option<ErrorCategory> {
    match value {
        "invalid-input" => Some(ErrorCategory::InvalidInput),
        "unsupported-capability" => Some(ErrorCategory::UnsupportedCapability),
        "authentication" => Some(ErrorCategory::Authentication),
        "permission-denied" => Some(ErrorCategory::PermissionDenied),
        "rate-limited" => Some(ErrorCategory::RateLimited),
        "protocol" => Some(ErrorCategory::Protocol),
        "timeout" => Some(ErrorCategory::Timeout),
        "cancelled" => Some(ErrorCategory::Cancelled),
        "resource-limit" => Some(ErrorCategory::ResourceLimit),
        "unavailable" => Some(ErrorCategory::Unavailable),
        "tool-failure" => Some(ErrorCategory::ToolFailure),
        "storage-failure" => Some(ErrorCategory::StorageFailure),
        "uncertain-outcome" => Some(ErrorCategory::UncertainOutcome),
        "internal" => Some(ErrorCategory::Internal),
        _ => None,
    }
}

fn parse_retry_guidance(value: &str) -> Option<RetryGuidance> {
    match value {
        "do_not_retry" => Some(RetryGuidance::DoNotRetry),
        "retry_after_backoff" => Some(RetryGuidance::RetryAfterBackoff),
        "safe_to_retry" => Some(RetryGuidance::SafeToRetry),
        _ => None,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let (pairs, tail) = text.as_bytes().as_chunks::<2>();
    if !tail.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        bytes.push((high << 4) | low);
    }
    Some(bytes)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn port_error(category: ErrorCategory, message: &'static str) -> AgentError {
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static safe peer port diagnostic")
}

fn invalid() -> AgentError {
    protocol_error("peer callback payload is invalid")
}

fn protocol_error(message: &'static str) -> AgentError {
    port_error(ErrorCategory::Protocol, message)
}

fn unavailable_error(message: &'static str) -> AgentError {
    port_error(ErrorCategory::Unavailable, message)
}

fn timeout_error() -> AgentError {
    port_error(ErrorCategory::Timeout, "peer callback deadline exceeded")
}

fn limit_error(message: &'static str) -> AgentError {
    port_error(ErrorCategory::ResourceLimit, message)
}

fn tool_outcome(
    status: ExecutionStatus,
    effect: EffectState,
    evidence: Evidence,
    content: &'static str,
) -> ToolOutcome {
    ToolOutcome::new(status, effect, evidence, content, false)
        .expect("static safe peer tool outcome")
}

fn tool_denied(message: &'static str) -> ToolOutcome {
    tool_outcome(
        ExecutionStatus::Denied,
        EffectState::NotStarted,
        Evidence::HostObserved,
        message,
    )
}

fn tool_before_dispatch(error: AgentError) -> ToolOutcome {
    match error.category() {
        ErrorCategory::Cancelled => tool_outcome(
            ExecutionStatus::Cancelled,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "peer tool call cancelled before dispatch",
        ),
        ErrorCategory::Timeout => tool_outcome(
            ExecutionStatus::TimedOut,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "peer tool deadline passed before dispatch",
        ),
        _ => tool_outcome(
            ExecutionStatus::Failed,
            EffectState::NotStarted,
            Evidence::HostObserved,
            "peer tool request was refused before dispatch",
        ),
    }
}

fn tool_after_dispatch(error: AgentError) -> ToolOutcome {
    match error.category() {
        ErrorCategory::Cancelled => tool_outcome(
            ExecutionStatus::Cancelled,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool call cancelled; effects are unconfirmed",
        ),
        ErrorCategory::Timeout => tool_outcome(
            ExecutionStatus::TimedOut,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool deadline exceeded; effects are unconfirmed",
        ),
        ErrorCategory::Protocol => tool_outcome(
            ExecutionStatus::Interrupted,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool response was malformed; effects are unconfirmed",
        ),
        _ => tool_outcome(
            ExecutionStatus::Interrupted,
            EffectState::Unknown,
            Evidence::Uncertain,
            "peer tool callback was lost; effects are unconfirmed",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use nxa_core::{
        CallId, CancellationToken, CredentialRef, ModelInstructions, NormalizedArgs, RunId,
        SessionId, TurnId,
    };

    type RecordedCall = (String, Value, Duration);
    type Responder = Box<dyn Fn(&str, &Value) -> Option<Value> + Send + Sync>;

    struct FakePeer {
        live: Arc<AtomicBool>,
        capabilities: Vec<&'static str>,
        calls: Mutex<Vec<RecordedCall>>,
        responder: Responder,
    }

    impl FakePeer {
        fn new<F>(live: Arc<AtomicBool>, capabilities: &[&'static str], responder: F) -> Arc<Self>
        where
            F: Fn(&str, &Value) -> Option<Value> + Send + Sync + 'static,
        {
            Arc::new(Self {
                live,
                capabilities: capabilities.to_vec(),
                calls: Mutex::new(Vec::new()),
                responder: Box::new(responder),
            })
        }

        fn calls(&self) -> Vec<RecordedCall> {
            self.calls.lock().expect("calls lockable").clone()
        }
    }

    impl PeerCallbacks for FakePeer {
        fn has(&self, capability: &str) -> bool {
            self.capabilities.contains(&capability)
        }

        fn live(&self) -> bool {
            self.live.load(Ordering::SeqCst)
        }

        fn call(&self, capability: &str, payload: Value, timeout: Duration) -> Option<Value> {
            self.calls.lock().expect("calls lockable").push((
                capability.to_owned(),
                payload.clone(),
                timeout,
            ));
            (self.responder)(capability, &payload)
        }
    }

    fn final_usage() -> Value {
        json!({
            "input_tokens": 3,
            "output_tokens": 4,
            "cache_read_input_tokens": null,
            "cache_write_input_tokens": null,
            "finality": "final",
        })
    }

    fn model_request() -> ModelRequest {
        let tool_id = ToolId::new("peer_probe", M0_REVISION).expect("tool id");
        let continuation =
            ContinuationData::new(PROVIDER_ADAPTER_IDENTITY, "profile-a", vec![1, 2, 3])
                .expect("continuation");
        let spec = ToolSpec::new(
            tool_id.clone(),
            "peer probe",
            r#"{"type":"object","properties":{},"additionalProperties":false}"#,
        )
        .expect("tool spec");
        ModelRequest::new(
            RunId::new("run-1").expect("run id"),
            TurnId::new("turn-1").expect("turn id"),
            "profile-a",
            vec![tool_id],
            Some(continuation),
            1024,
        )
        .expect("request")
        .with_session(SessionId::new("session-1").expect("session id"))
        .with_max_output_tokens(512)
        .expect("max output tokens")
        .with_reasoning_effort(nxa_core::ReasoningEffort::Low)
        .with_instructions(ModelInstructions::new("agent", "environment").expect("instructions"))
        .expect("instructions accepted")
        .with_tool_definitions(vec![spec])
        .expect("tool definitions accepted")
        .with_conversation(vec![
            ModelContextItem::user_text("hello").expect("user text"),
            ModelContextItem::assistant_text_with_reasoning(
                "item-1",
                "answer",
                Some("thinking".to_owned()),
            )
            .expect("assistant text"),
        ])
        .expect("conversation accepted")
    }

    fn provider_context(token: CancellationToken, deadline: Instant) -> ProviderContext {
        ProviderContext::new(Duration::ZERO, false, None).with_control(token, deadline)
    }

    fn tool_spec() -> ToolSpec {
        ToolSpec::new(
            ToolId::new("peer_probe", M0_REVISION).expect("tool id"),
            "peer probe",
            r#"{"type":"object","properties":{},"additionalProperties":false}"#,
        )
        .expect("tool spec")
    }

    fn tool_call(spec: &ToolSpec) -> ToolCall {
        ToolCall::new(
            RunId::new("run-1").expect("run id"),
            TurnId::new("turn-1").expect("turn id"),
            CallId::new("call-1").expect("call id"),
            spec.id().clone(),
            NormalizedArgs::new(r#"{"value":"x"}"#).expect("args"),
        )
    }

    fn tool_context(budget: usize) -> ToolContext {
        let scope = ApprovedScope::new("project-read").expect("scope");
        ToolContext::new(budget, Duration::ZERO, false, scope)
            .expect("tool context")
            .with_control(
                CancellationToken::new(),
                Instant::now() + Duration::from_secs(5),
            )
    }

    fn tool_adapter(peer: Arc<dyn PeerCallbacks>, capability: &'static str) -> ToolAdapter {
        ToolAdapter {
            peer,
            backend: "peer-backend".to_owned(),
            spec: tool_spec(),
            capability,
            timeout: Duration::from_secs(5),
        }
    }

    fn actions(calls: &[RecordedCall]) -> Vec<&str> {
        calls
            .iter()
            .filter_map(|call| call.1.get("action").and_then(Value::as_str))
            .collect()
    }

    #[test]
    fn empty_provider_request_preserves_array_and_null_fields() {
        let request = ModelRequest::new(
            RunId::new("run-1").unwrap(),
            TurnId::new("turn-1").unwrap(),
            "profile-a",
            Vec::new(),
            None,
            1024,
        )
        .unwrap();
        let encoded = encode_model_request(&request);
        for key in ["enabled_tools", "tool_definitions", "conversation"] {
            assert_eq!(encoded[key], json!([]));
        }
        assert_eq!(encoded.get("continuation"), Some(&Value::Null));
    }

    #[test]
    fn provider_streams_pull_chunks_and_requires_close() {
        let live = Arc::new(AtomicBool::new(true));
        let pulls = Arc::new(AtomicUsize::new(0));
        let peer_pulls = Arc::clone(&pulls);
        let peer = FakePeer::new(
            Arc::clone(&live),
            &[PROVIDER_CAPABILITY],
            move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                "open" => Some(json!({"stream": "stream-1"})),
                "pull" => match peer_pulls.fetch_add(1, Ordering::SeqCst) {
                    0 => Some(json!({
                        "stream": "stream-1",
                        "events": [{"type": "text_delta", "item_key": "item-1", "text": "hel"}],
                        "done": false,
                    })),
                    1 => Some(json!({
                        "stream": "stream-1",
                        "events": [
                            {"type": "text_delta", "item_key": "item-1", "text": "lo"},
                            {
                                "type": "turn_finished",
                                "reason": "stop",
                                "usage": final_usage(),
                                "continuation": null,
                            },
                        ],
                        "done": true,
                    })),
                    _ => None,
                },
                "close" => Some(json!({"stream": "stream-1", "closed": true})),
                _ => None,
            },
        );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let context = ProviderContext::new(
            Duration::ZERO,
            false,
            Some(CredentialRef::new("UNLISTED_SECRET_ENV").expect("credential reference")),
        )
        .with_control(
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(5),
        );
        let seen: Arc<Mutex<Vec<ProviderEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        let sink = move |event: ProviderEvent| {
            sink_seen.lock().expect("sink lockable").push(event);
        };
        let events = adapter.stream_with_sink(&model_request(), &context, &sink);
        assert_eq!(events.len(), 3);
        assert!(matches!(
            &events[2],
            ProviderEvent::TurnFinished(done)
                if done.reason() == FinishReason::Stop
                    && done.usage().finality() == UsageFinality::Final
        ));
        let seen = seen.lock().expect("sink lockable");
        assert_eq!(seen.len(), 2);
        assert!(
            seen.iter()
                .all(|event| matches!(event, ProviderEvent::TextDelta { .. }))
        );
        let calls = peer.calls();
        assert_eq!(actions(&calls), vec!["open", "pull", "pull", "close"]);
        assert!(calls.iter().all(|call| call.0 == PROVIDER_CAPABILITY));
        assert!(
            calls[..3]
                .iter()
                .all(|call| !call.2.is_zero() && call.2 <= CALLBACK_TIMEOUT)
        );
        assert_eq!(calls[3].2, CLEANUP_TIMEOUT);
        let request = &calls[0].1["request"];
        assert_eq!(request["run"], json!("run-1"));
        assert_eq!(request["session"], json!("session-1"));
        assert_eq!(request["max_output_tokens"], json!(512));
        assert_eq!(request["reasoning_effort"], json!("low"));
        assert_eq!(request["continuation"]["bytes_hex"], json!("010203"));
        assert_eq!(request["conversation"][0]["type"], json!("user_text"));
        assert_eq!(request["tool_definitions"][0]["name"], json!("peer_probe"));
        let open_text = serde_json::to_string(&calls[0].1).expect("open payload serializes");
        assert!(!open_text.contains("UNLISTED_SECRET_ENV"));
        assert!(adapter.supports_incremental_streaming());
        assert_eq!(adapter.adapter_identity(), PROVIDER_ADAPTER_IDENTITY);
    }

    #[test]
    fn provider_pending_pull_waits_and_then_accepts_terminal() {
        let live = Arc::new(AtomicBool::new(true));
        let pulls = Arc::new(AtomicUsize::new(0));
        let peer_pulls = Arc::clone(&pulls);
        let peer = FakePeer::new(
            Arc::clone(&live),
            &[PROVIDER_CAPABILITY],
            move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                "open" => Some(json!({"stream": "stream-2"})),
                "pull" => match peer_pulls.fetch_add(1, Ordering::SeqCst) {
                    0 => Some(json!({"stream": "stream-2", "pending": true})),
                    1 => Some(json!({
                        "stream": "stream-2",
                        "events": [{
                            "type": "turn_finished",
                            "reason": "stop",
                            "usage": final_usage(),
                            "continuation": null,
                        }],
                        "done": true,
                    })),
                    _ => None,
                },
                "close" => Some(json!({"stream": "stream-2", "closed": true})),
                _ => None,
            },
        );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let context = provider_context(
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(5),
        );
        let events = adapter.stream(&model_request(), &context);
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::TurnFinished(done)] if done.reason() == FinishReason::Stop
        ));
        assert_eq!(
            actions(&peer.calls()),
            vec!["open", "pull", "pull", "close"]
        );
    }

    #[test]
    fn provider_loss_and_close_failure_fail_closed() {
        let live = Arc::new(AtomicBool::new(true));
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[PROVIDER_CAPABILITY],
                |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"stream": "stream-3"})),
                    "pull" => None,
                    "close" => Some(json!({"stream": "stream-3", "closed": true})),
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let context = provider_context(
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(5),
        );
        let events = adapter.stream(&model_request(), &context);
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Unavailable
        ));
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);

        let live = Arc::new(AtomicBool::new(true));
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[PROVIDER_CAPABILITY],
                |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"stream": "stream-4"})),
                    "pull" => Some(json!({
                        "stream": "stream-4",
                        "events": [{
                            "type": "turn_finished",
                            "reason": "stop",
                            "usage": final_usage(),
                            "continuation": null,
                        }],
                        "done": true,
                    })),
                    "close" => None,
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let events = adapter.stream(&model_request(), &context);
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Unavailable
        ));
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
    }

    #[test]
    fn provider_malformed_chunk_fails_closed_and_closes() {
        let live = Arc::new(AtomicBool::new(true));
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[PROVIDER_CAPABILITY],
                |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"stream": "stream-5"})),
                    "pull" => Some(json!({
                        "stream": "stream-5",
                        "events": [{
                            "type": "text_delta",
                            "item_key": "item-1",
                            "text": "x",
                            "extra": true,
                        }],
                        "done": true,
                    })),
                    "close" => Some(json!({"stream": "stream-5", "closed": true})),
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let context = provider_context(
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(5),
        );
        let events = adapter.stream(&model_request(), &context);
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Protocol
        ));
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
    }

    #[test]
    fn provider_cancellation_is_prompt_and_closes_once() {
        let live = Arc::new(AtomicBool::new(true));
        let token = CancellationToken::new();
        let peer_token = token.clone();
        let peer = FakePeer::new(
            Arc::clone(&live),
            &[PROVIDER_CAPABILITY],
            move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                "open" => Some(json!({"stream": "stream-6"})),
                "pull" => {
                    peer_token.cancel();
                    Some(json!({"stream": "stream-6", "pending": true}))
                }
                "close" => Some(json!({"stream": "stream-6", "closed": true})),
                _ => None,
            },
        );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let context = provider_context(token, Instant::now() + Duration::from_secs(5));
        let started = Instant::now();
        let events = adapter.stream(&model_request(), &context);
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Cancelled
        ));
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
    }

    #[test]
    fn provider_pre_cancelled_and_unsupported_make_no_callbacks() {
        let live = Arc::new(AtomicBool::new(true));
        let peer = FakePeer::new(Arc::clone(&live), &[PROVIDER_CAPABILITY], |_, _| {
            panic!("pre-cancelled provider must not call the peer")
        });
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let token = CancellationToken::new();
        token.cancel();
        let context = provider_context(token, Instant::now() + Duration::from_secs(5));
        let events = adapter.stream(&model_request(), &context);
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Cancelled
        ));
        assert!(peer.calls().is_empty());

        let live = Arc::new(AtomicBool::new(true));
        let peer = FakePeer::new(live, &[], |_, _| {
            panic!("unsupported provider must not call the peer")
        });
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let context = provider_context(
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(5),
        );
        let events = adapter.stream(&model_request(), &context);
        assert!(matches!(
            events.as_slice(),
            [ProviderEvent::Failed(error)] if error.category() == ErrorCategory::Unavailable
        ));
        assert!(peer.calls().is_empty());
    }

    #[test]
    fn provider_failed_event_is_a_closed_terminal_failure() {
        let live = Arc::new(AtomicBool::new(true));
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[PROVIDER_CAPABILITY],
                |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"stream": "stream-7"})),
                    "pull" => Some(json!({
                        "stream": "stream-7",
                        "events": [{
                            "type": "failed",
                            "error": {
                                "category": "rate-limited",
                                "retry": "retry_after_backoff",
                                "message": "upstream busy",
                            },
                        }],
                        "done": true,
                    })),
                    "close" => Some(json!({"stream": "stream-7", "closed": true})),
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = ProviderAdapter {
            peer: callbacks,
            timeout: Duration::from_secs(5),
        };
        let context = provider_context(
            CancellationToken::new(),
            Instant::now() + Duration::from_secs(5),
        );
        let events = adapter.stream(&model_request(), &context);
        match events.as_slice() {
            [ProviderEvent::Failed(error)] => {
                assert_eq!(error.category(), ErrorCategory::RateLimited);
                assert_eq!(error.retry(), RetryGuidance::RetryAfterBackoff);
                assert_eq!(error.message(), "upstream busy");
            }
            _ => panic!("expected one failed terminal event"),
        }
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
    }

    #[test]
    fn tool_and_backend_stream_invoke_outcomes_and_close() {
        for capability in [TOOL_CAPABILITY, BACKEND_CAPABILITY] {
            let live = Arc::new(AtomicBool::new(true));
            let spec = tool_spec();
            let tool_name = spec.id().name().to_owned();
            let peer =
                FakePeer::new(
                    Arc::clone(&live),
                    &[capability],
                    move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                        "open" => Some(json!({"handle": "handle-1"})),
                        "pull" => Some(json!({
                            "handle": "handle-1",
                            "outcome": {
                                "tool": tool_name.as_str(),
                                "revision": 0,
                                "status": "succeeded",
                                "effect": "known_applied",
                                "content": "ok",
                                "truncated": false,
                            },
                        })),
                        "close" => Some(json!({"handle": "handle-1", "closed": true})),
                        _ => None,
                    },
                );
            let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
            let adapter = tool_adapter(callbacks, capability);
            let call = tool_call(&spec);
            let context = tool_context(4096);
            let outcome = adapter.execute(&call, &context);
            assert_eq!(outcome.status(), ExecutionStatus::Succeeded);
            assert_eq!(outcome.effect(), EffectState::KnownApplied);
            assert_eq!(outcome.evidence(), Evidence::PluginReported);
            assert_eq!(outcome.content(), "ok");
            assert!(!outcome.is_truncated());
            let calls = peer.calls();
            assert_eq!(actions(&calls), vec!["open", "pull", "close"]);
            assert!(calls.iter().all(|call| call.0 == capability));
            assert!(
                calls[..2]
                    .iter()
                    .all(|call| !call.2.is_zero() && call.2 <= CALLBACK_TIMEOUT)
            );
            assert_eq!(calls[2].2, CLEANUP_TIMEOUT);
            let open = &calls[0].1;
            assert_eq!(open["backend"], json!("peer-backend"));
            assert_eq!(open["tool"], json!("peer_probe"));
            assert_eq!(open["revision"], json!(0));
            assert_eq!(open["call"]["arguments_json"], json!(r#"{"value":"x"}"#));
            assert_eq!(open["scope"], json!("project-read"));
            assert_eq!(open["output_budget_bytes"], json!(4096));
            assert!(
                open["timeout_ms"]
                    .as_u64()
                    .is_some_and(|millis| millis > 0 && millis <= 5000)
            );
            assert!(adapter.available());
            assert_eq!(adapter.availability(), ToolAvailability::Revocable);
            assert_eq!(adapter.backend_state(), BackendState::Ready);
        }
    }

    #[test]
    fn tool_outcome_is_budgeted_and_peer_cannot_supply_evidence() {
        let live = Arc::new(AtomicBool::new(true));
        let spec = tool_spec();
        let tool_name = spec.id().name().to_owned();
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[TOOL_CAPABILITY],
                move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"handle": "handle-2"})),
                    "pull" => Some(json!({
                        "handle": "handle-2",
                        "outcome": {
                            "tool": tool_name.as_str(),
                            "revision": 0,
                            "status": "succeeded",
                            "effect": "known_applied",
                            "content": "abcdef",
                            "truncated": false,
                        },
                    })),
                    "close" => Some(json!({"handle": "handle-2", "closed": true})),
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let outcome = adapter.execute(&tool_call(&spec), &tool_context(3));
        assert_eq!(outcome.content(), "abc");
        assert!(outcome.is_truncated());
        assert_eq!(outcome.evidence(), Evidence::PluginReported);

        let live = Arc::new(AtomicBool::new(true));
        let spec = tool_spec();
        let tool_name = spec.id().name().to_owned();
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[TOOL_CAPABILITY],
                move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"handle": "handle-3"})),
                    "pull" => Some(json!({
                        "handle": "handle-3",
                        "outcome": {
                            "tool": tool_name.as_str(),
                            "revision": 0,
                            "status": "succeeded",
                            "effect": "known_applied",
                            "evidence": "host_observed",
                            "content": "ok",
                            "truncated": false,
                        },
                    })),
                    "close" => Some(json!({"handle": "handle-3", "closed": true})),
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let outcome = adapter.execute(&tool_call(&spec), &tool_context(4096));
        assert_eq!(outcome.status(), ExecutionStatus::Interrupted);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
    }

    #[test]
    fn tool_loss_malformed_and_close_failure_are_uncertain() {
        for close_works in [true, false] {
            let live = Arc::new(AtomicBool::new(true));
            let spec = tool_spec();
            let tool_name = spec.id().name().to_owned();
            let peer =
                FakePeer::new(
                    Arc::clone(&live),
                    &[TOOL_CAPABILITY],
                    move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                        "open" => Some(json!({"handle": "handle-4"})),
                        "pull" if close_works => Some(json!({
                            "handle": "handle-4",
                            "outcome": {
                                "tool": tool_name.as_str(),
                                "revision": 0,
                                "status": "succeeded",
                                "effect": "known_applied",
                                "content": "ok",
                                "truncated": false,
                            },
                        })),
                        "pull" => None,
                        "close" if close_works => None,
                        "close" => Some(json!({"handle": "handle-4", "closed": true})),
                        _ => None,
                    },
                );
            let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
            let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
            let outcome = adapter.execute(&tool_call(&spec), &tool_context(4096));
            assert_eq!(outcome.status(), ExecutionStatus::Interrupted);
            assert_eq!(outcome.effect(), EffectState::Unknown);
            assert_eq!(outcome.evidence(), Evidence::Uncertain);
            assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
        }
    }

    #[test]
    fn tool_cancellation_is_prompt_and_cleanup_runs() {
        let live = Arc::new(AtomicBool::new(true));
        let token = CancellationToken::new();
        let peer_token = token.clone();
        let spec = tool_spec();
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[TOOL_CAPABILITY],
                move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"handle": "handle-5"})),
                    "pull" => {
                        peer_token.cancel();
                        Some(json!({"handle": "handle-5", "pending": true}))
                    }
                    "close" => Some(json!({"handle": "handle-5", "closed": true})),
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let scope = ApprovedScope::new("project-read").expect("scope");
        let context = ToolContext::new(4096, Duration::ZERO, false, scope)
            .expect("context")
            .with_control(token, Instant::now() + Duration::from_secs(5));
        let started = Instant::now();
        let outcome = adapter.execute(&tool_call(&spec), &context);
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(outcome.status(), ExecutionStatus::Cancelled);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
        assert_eq!(actions(&peer.calls()), vec!["open", "pull", "close"]);
    }

    #[test]
    fn tool_loss_of_connection_stops_dispatch_without_a_close_callback() {
        let live = Arc::new(AtomicBool::new(true));
        let peer_live = Arc::clone(&live);
        let peer =
            FakePeer::new(
                Arc::clone(&live),
                &[TOOL_CAPABILITY],
                move |_, payload| match payload.get("action").and_then(Value::as_str)? {
                    "open" => Some(json!({"handle": "handle-6"})),
                    "pull" => {
                        peer_live.store(false, Ordering::SeqCst);
                        Some(json!({"handle": "handle-6", "pending": true}))
                    }
                    _ => None,
                },
            );
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let outcome = adapter.execute(&tool_call(&tool_spec()), &tool_context(4096));
        assert_eq!(outcome.status(), ExecutionStatus::Interrupted);
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
        assert_eq!(actions(&peer.calls()), vec!["open", "pull"]);
        assert!(!adapter.available());
        assert_eq!(adapter.availability(), ToolAvailability::Revoked);
        assert_eq!(adapter.backend_state(), BackendState::Unavailable);
        assert!(
            adapter
                .bind_dispatch_scope(ApprovedScope::new("project-read").expect("scope"))
                .is_none()
        );
    }

    #[test]
    fn tool_pre_dispatch_checks_make_no_callbacks() {
        let live = Arc::new(AtomicBool::new(true));
        let peer = FakePeer::new(Arc::clone(&live), &[], |_, _| {
            panic!("unsupported tool must not call the peer")
        });
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let spec = tool_spec();
        let outcome = adapter.execute(&tool_call(&spec), &tool_context(4096));
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert!(peer.calls().is_empty());

        let live = Arc::new(AtomicBool::new(true));
        let peer = FakePeer::new(Arc::clone(&live), &[TOOL_CAPABILITY], |_, _| {
            panic!("pre-cancelled tool must not call the peer")
        });
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let token = CancellationToken::new();
        token.cancel();
        let scope = ApprovedScope::new("project-read").expect("scope");
        let context = ToolContext::new(4096, Duration::ZERO, false, scope)
            .expect("context")
            .with_control(token, Instant::now() + Duration::from_secs(5));
        let outcome = adapter.execute(&tool_call(&spec), &context);
        assert_eq!(outcome.status(), ExecutionStatus::Cancelled);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert_eq!(outcome.evidence(), Evidence::HostObserved);
        assert!(peer.calls().is_empty());

        let live = Arc::new(AtomicBool::new(true));
        let peer = FakePeer::new(Arc::clone(&live), &[TOOL_CAPABILITY], |_, _| {
            panic!("mismatched tool must not call the peer")
        });
        let callbacks: Arc<dyn PeerCallbacks> = peer.clone();
        let adapter = tool_adapter(callbacks, TOOL_CAPABILITY);
        let other = ToolSpec::new(
            ToolId::new("other_tool", M0_REVISION).expect("tool id"),
            "other",
            r#"{"type":"object"}"#,
        )
        .expect("spec");
        let outcome = adapter.execute(&tool_call(&other), &tool_context(4096));
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert!(peer.calls().is_empty());
    }

    fn valid_config() -> Value {
        json!({
            "provider": {"id": "peer-provider", "model": "peer-model", "timeout_ms": 1500},
            "tools": {
                "backend": "peer-backend",
                "timeout_ms": 2000,
                "entries": [
                    {
                        "id": "peer_read",
                        "description": "read through the peer",
                        "input_schema": {"type": "object", "properties": {}},
                        "access": "read",
                        "capability": "tool.invoke.v1",
                    },
                    {
                        "id": "peer_write",
                        "description": "write through the peer",
                        "input_schema": {"type": "object", "additionalProperties": false},
                        "access": "mutation",
                        "capability": "backend.execute.v1",
                    },
                    {
                        "id": "peer_exec",
                        "description": "execute through the peer",
                        "input_schema": {"type": "object"},
                        "access": "process",
                        "capability": "backend.execute.v1",
                    }
                ]
            }
        })
    }

    #[test]
    fn config_parses_closed_operator_schema_and_explicit_classifications() {
        let config = parse_config(&valid_config()).expect("valid config");
        let provider = config.provider.expect("provider");
        assert_eq!(provider.id, "peer-provider");
        assert_eq!(provider.model, "peer-model");
        assert_eq!(provider.timeout, Duration::from_millis(1500));
        let tools = config.tools.expect("tools");
        assert_eq!(tools.backend, "peer-backend");
        assert_eq!(tools.timeout, Duration::from_millis(2000));
        assert_eq!(tools.entries.len(), 3);
        assert_eq!(tools.entries[0].access, ToolAccess::Read);
        assert_eq!(tools.entries[0].capability.name(), TOOL_CAPABILITY);
        assert_eq!(tools.entries[1].access, ToolAccess::Mutation);
        assert_eq!(tools.entries[1].capability.name(), BACKEND_CAPABILITY);
        assert_eq!(tools.entries[2].access, ToolAccess::Process);
        assert_eq!(
            serde_json::from_str::<Value>(tools.entries[0].spec.input_schema_json())
                .expect("schema json"),
            json!({"type": "object", "properties": {}})
        );
        let empty = parse_config(&json!({})).expect("empty config");
        assert!(empty.provider.is_none() && empty.tools.is_none());
        assert!(
            parse_config(&json!({"provider": {"id": "p", "model": "m"}}))
                .expect("provider only")
                .tools
                .is_none()
        );
        let tools_only = json!({
            "tools": {
                "backend": "b",
                "entries": [{
                    "id": "t",
                    "description": "tool",
                    "input_schema": {"type": "object"},
                    "access": "read",
                    "capability": "tool.invoke.v1",
                }]
            }
        });
        assert!(
            parse_config(&tools_only)
                .expect("tools only")
                .provider
                .is_none()
        );
    }

    #[test]
    fn config_rejects_unknown_fields_bad_limits_and_unclassified_tools() {
        assert!(parse_config(&json!("not-an-object")).is_err());
        assert!(parse_config(&json!({"extra": true})).is_err());
        assert!(parse_config(&json!({"provider": {"id": "p", "model": "m", "extra": 1}})).is_err());
        assert!(parse_config(&json!({"provider": {"id": "@free", "model": "m"}})).is_err());
        assert!(
            parse_config(&json!({"provider": {"id": "p", "model": "m", "timeout_ms": 50}}))
                .is_err()
        );
        assert!(
            parse_config(&json!({"provider": {"id": "p", "model": "m", "timeout_ms": 60_001}}))
                .is_err()
        );
        assert!(parse_config(&json!({"provider": {"id": "p"}})).is_err());
        assert!(parse_config(&json!({"tools": {"backend": "b", "entries": []}})).is_err());
        assert!(
            parse_config(&json!({"tools": {"backend": "bad label", "entries": [{
                "id": "t", "description": "d", "input_schema": {"type": "object"},
                "access": "read", "capability": "tool.invoke.v1"
            }]}}))
            .is_err()
        );
        let mut missing_access = valid_config();
        missing_access["tools"]["entries"][0]
            .as_object_mut()
            .expect("entry object")
            .remove("access");
        assert!(parse_config(&missing_access).is_err());
        let mut unknown_access = valid_config();
        unknown_access["tools"]["entries"][0]["access"] = json!("unknown");
        assert!(parse_config(&unknown_access).is_err());
        let mut bad_capability = valid_config();
        bad_capability["tools"]["entries"][0]["capability"] = json!("provider.stream.v1");
        assert!(parse_config(&bad_capability).is_err());
        let mut empty_schema = valid_config();
        empty_schema["tools"]["entries"][0]["input_schema"] = json!([]);
        assert!(parse_config(&empty_schema).is_err());
        let mut duplicate = valid_config();
        duplicate["tools"]["entries"][1]["id"] = json!("peer_read");
        assert!(parse_config(&duplicate).is_err());
        let mut entry_extra = valid_config();
        entry_extra["tools"]["entries"][0]["access_origin"] = json!("peer");
        assert!(parse_config(&entry_extra).is_err());
    }
}
