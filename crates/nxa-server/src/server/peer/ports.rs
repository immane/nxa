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

mod capabilities;
use capabilities::*;
mod provider;
use provider::*;
mod tool;
use tool::*;
mod continuation;
use continuation::*;
mod codec;
use codec::*;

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

#[cfg(test)]
mod tests;
