//! Guest-side provider HTTP transport over the browser Provider Bridge.
//!
//! The guest agent owns a root-managed Unix socket. Requests are structured
//! method/URL/header metadata plus a body stream; the browser Worker performs
//! the HTTPS fetch through the admitted Direct/Offline bridge and returns
//! status/headers/body frames. Rust keeps request encoding, SSE parsing,
//! tool-call validation, usage accounting and retry policy.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use nxa_core::{AgentError, ErrorCategory, ProviderContext, ProviderEvent, RetryGuidance};
use serde_json::{Map, Value, json};

use super::{ChunkSource, check_live};

const MAGIC: &[u8; 4] = b"NXB1";
const HEADER_BYTES: usize = 12;
const MAX_PAYLOAD: usize = 4000;
const MAX_METADATA_BYTES: usize = 16 * 1024;
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_RESPONSE_HEAD_BYTES: usize = 16_000;

const OPEN: u8 = 1;
const META: u8 = 2;
const BODY: u8 = 3;
const END: u8 = 4;
const HEAD: u8 = 0x81;
const HEAD_META: u8 = 0x82;
const DATA: u8 = 0x83;
const CLOSE: u8 = 0x84;
const ERROR: u8 = 0x85;

fn bridge_error(category: ErrorCategory, message: &'static str) -> ProviderEvent {
    ProviderEvent::Failed(
        AgentError::new(category, message, RetryGuidance::DoNotRetry)
            .expect("static bridge error builds"),
    )
}

fn bridge_failure(code: &str) -> ProviderEvent {
    let (category, message) = match code {
        "offline" => (
            ErrorCategory::UnsupportedCapability,
            "provider network is offline",
        ),
        "denied" => (
            ErrorCategory::PermissionDenied,
            "provider request was denied by browser policy",
        ),
        "unsupported" => (
            ErrorCategory::UnsupportedCapability,
            "provider transport is unsupported",
        ),
        "invalid" => (
            ErrorCategory::InvalidInput,
            "provider request was rejected before network",
        ),
        "limit" | "quota" => (
            ErrorCategory::ResourceLimit,
            "provider browser transport limit reached",
        ),
        "cancelled" => (ErrorCategory::Cancelled, "provider call was cancelled"),
        "timeout" => (ErrorCategory::Timeout, "provider request timed out"),
        _ => (ErrorCategory::Protocol, "provider network request failed"),
    };
    bridge_error(category, message)
}

struct RequestMetadata {
    method: String,
    url: String,
    headers: Map<String, Value>,
}

fn parse_request_metadata(head: &[u8]) -> Result<RequestMetadata, ProviderEvent> {
    let head = std::str::from_utf8(head).map_err(|_| {
        bridge_error(
            ErrorCategory::InvalidInput,
            "provider request head is invalid",
        )
    })?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or_else(|| {
        bridge_error(
            ErrorCategory::InvalidInput,
            "provider request line is missing",
        )
    })?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .filter(|method| !method.is_empty())
        .ok_or_else(|| {
            bridge_error(
                ErrorCategory::InvalidInput,
                "provider request method is missing",
            )
        })?;
    let target = parts
        .next()
        .filter(|target| target.starts_with('/'))
        .ok_or_else(|| {
            bridge_error(
                ErrorCategory::InvalidInput,
                "provider request target is missing",
            )
        })?;
    if parts.next() != Some("HTTP/1.1") || parts.next().is_some() {
        return Err(bridge_error(
            ErrorCategory::InvalidInput,
            "provider request line is invalid",
        ));
    }
    let mut host = None;
    let mut headers = Map::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(bridge_error(
                ErrorCategory::InvalidInput,
                "provider request header is invalid",
            ));
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if name.is_empty() || value.bytes().any(|byte| byte == b'\r' || byte == b'\n') {
            return Err(bridge_error(
                ErrorCategory::InvalidInput,
                "provider request header is invalid",
            ));
        }
        if name == "host" {
            host = Some(value.to_owned());
            continue;
        }
        if matches!(
            name.as_str(),
            "content-length"
                | "connection"
                | "transfer-encoding"
                | "upgrade"
                | "accept-encoding"
                | "origin"
                | "referer"
                | "cookie"
                | "user-agent"
                | "proxy-authorization"
                | "proxy-connection"
                | "keep-alive"
        ) {
            continue;
        }
        headers.insert(name, Value::String(value.to_owned()));
    }
    let host = host
        .filter(|host| !host.is_empty() && !host.bytes().any(|byte| byte.is_ascii_control()))
        .ok_or_else(|| {
            bridge_error(
                ErrorCategory::InvalidInput,
                "provider host header is missing",
            )
        })?;
    let url = format!("https://{host}{target}");
    if url.len() > 2048 {
        return Err(bridge_error(
            ErrorCategory::InvalidInput,
            "provider URL is too large",
        ));
    }
    Ok(RequestMetadata {
        method: method.to_owned(),
        url,
        headers,
    })
}

fn encode_frame(frame_type: u8, payload: &[u8]) -> Result<Vec<u8>, ProviderEvent> {
    if payload.len() > MAX_PAYLOAD {
        return Err(bridge_error(
            ErrorCategory::InvalidInput,
            "provider bridge frame is too large",
        ));
    }
    let mut frame = Vec::with_capacity(HEADER_BYTES + payload.len());
    frame.extend_from_slice(MAGIC);
    frame.push(frame_type);
    frame.push(0);
    frame.extend_from_slice(&[0u8, 0u8]);
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

fn write_live(
    stream: &mut UnixStream,
    bytes: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
    quantum: Duration,
) -> Result<(), ProviderEvent> {
    let mut remaining = bytes;
    while !remaining.is_empty() {
        check_live(context, deadline)?;
        match stream.write(remaining) {
            Ok(0) => {
                return Err(bridge_error(
                    ErrorCategory::Unavailable,
                    "provider bridge closed while writing",
                ));
            }
            Ok(written) => remaining = &remaining[written..],
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                std::thread::sleep(
                    quantum
                        .min(Duration::from_millis(5))
                        .max(Duration::from_millis(1)),
                );
            }
            Err(_) => {
                return Err(bridge_error(
                    ErrorCategory::Unavailable,
                    "provider bridge write failed",
                ));
            }
        }
    }
    Ok(())
}

fn write_frame(
    stream: &mut UnixStream,
    frame_type: u8,
    payload: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
    quantum: Duration,
) -> Result<(), ProviderEvent> {
    let frame = encode_frame(frame_type, payload)?;
    write_live(stream, &frame, context, deadline, quantum)
}

pub(super) struct BridgeSource {
    stream: UnixStream,
    buffer: Vec<u8>,
    head_expected: Option<usize>,
    head_data: Vec<u8>,
    done: bool,
}

fn spawn_bridge(
    socket_path: &Path,
    head: &[u8],
    body: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
    quantum: Duration,
) -> Result<BridgeSource, ProviderEvent> {
    check_live(context, deadline)?;
    let metadata = parse_request_metadata(head)?;
    let metadata_bytes = serde_json::to_vec(&json!({
        "method": metadata.method,
        "url": metadata.url,
        "headers": metadata.headers,
    }))
    .map_err(|_| {
        bridge_error(
            ErrorCategory::InvalidInput,
            "provider request metadata is invalid",
        )
    })?;
    if metadata_bytes.is_empty() || metadata_bytes.len() > MAX_METADATA_BYTES {
        return Err(bridge_error(
            ErrorCategory::InvalidInput,
            "provider request metadata is too large",
        ));
    }
    if body.len() > MAX_REQUEST_BYTES {
        return Err(bridge_error(
            ErrorCategory::InvalidInput,
            "provider request body is too large",
        ));
    }
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|_| bridge_error(ErrorCategory::Unavailable, "provider bridge is unavailable"))?;
    stream
        .set_nonblocking(true)
        .map_err(|_| bridge_error(ErrorCategory::Unavailable, "provider bridge setup failed"))?;

    let first = metadata_bytes.len().min(MAX_PAYLOAD - 4);
    let mut open = Vec::with_capacity(4 + first);
    open.extend_from_slice(&(metadata_bytes.len() as u32).to_be_bytes());
    open.extend_from_slice(&metadata_bytes[..first]);
    write_frame(&mut stream, OPEN, &open, context, deadline, quantum)?;
    let mut offset = first;
    while offset < metadata_bytes.len() {
        let end = (offset + MAX_PAYLOAD).min(metadata_bytes.len());
        write_frame(
            &mut stream,
            META,
            &metadata_bytes[offset..end],
            context,
            deadline,
            quantum,
        )?;
        offset = end;
    }
    for chunk in body.chunks(MAX_PAYLOAD) {
        write_frame(&mut stream, BODY, chunk, context, deadline, quantum)?;
    }
    write_frame(&mut stream, END, &[], context, deadline, quantum)?;
    Ok(BridgeSource {
        stream,
        buffer: Vec::new(),
        head_expected: None,
        head_data: Vec::new(),
        done: false,
    })
}

fn build_response_head(metadata: &[u8]) -> Result<Vec<u8>, ProviderEvent> {
    let value: Value = serde_json::from_slice(metadata)
        .map_err(|_| bridge_error(ErrorCategory::Protocol, "provider response head is invalid"))?;
    let status = value
        .get("status")
        .and_then(Value::as_u64)
        .filter(|status| (100..=599).contains(status))
        .ok_or_else(|| {
            bridge_error(
                ErrorCategory::Protocol,
                "provider response status is invalid",
            )
        })?;
    let headers = value
        .get("headers")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            bridge_error(
                ErrorCategory::Protocol,
                "provider response headers are invalid",
            )
        })?;
    if headers.len() > 512 {
        return Err(bridge_error(
            ErrorCategory::Protocol,
            "provider response headers are too large",
        ));
    }
    let mut head = format!("HTTP/1.1 {status} Bridge\r\n");
    for entry in headers {
        let Some(pair) = entry.as_array() else {
            return Err(bridge_error(
                ErrorCategory::Protocol,
                "provider response headers are invalid",
            ));
        };
        let (Some(name), Some(value)) = (
            pair.first().and_then(Value::as_str),
            pair.get(1).and_then(Value::as_str),
        ) else {
            return Err(bridge_error(
                ErrorCategory::Protocol,
                "provider response headers are invalid",
            ));
        };
        if name.is_empty()
            || name.len() > 128
            || value.len() > 16 * 1024
            || name
                .bytes()
                .any(|byte| byte == b'\r' || byte == b'\n' || byte == b':')
            || value.bytes().any(|byte| byte == b'\r' || byte == b'\n')
        {
            return Err(bridge_error(
                ErrorCategory::Protocol,
                "provider response headers are invalid",
            ));
        }
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "content-length"
                | "transfer-encoding"
                | "content-encoding"
                | "connection"
                | "keep-alive"
        ) {
            continue;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
        if head.len() > MAX_RESPONSE_HEAD_BYTES {
            return Err(bridge_error(
                ErrorCategory::Protocol,
                "provider response head is too large",
            ));
        }
    }
    head.push_str("\r\n");
    Ok(head.into_bytes())
}

impl BridgeSource {
    fn take_frame(&mut self) -> Result<Option<(u8, Vec<u8>)>, ProviderEvent> {
        if self.buffer.len() < HEADER_BYTES {
            return Ok(None);
        }
        if self.buffer.get(..4) != Some(MAGIC.as_slice()) {
            return Err(bridge_error(
                ErrorCategory::Protocol,
                "provider bridge framing is invalid",
            ));
        }
        let length = u32::from_be_bytes([
            self.buffer[8],
            self.buffer[9],
            self.buffer[10],
            self.buffer[11],
        ]) as usize;
        if length > MAX_PAYLOAD {
            return Err(bridge_error(
                ErrorCategory::Protocol,
                "provider bridge frame is too large",
            ));
        }
        if self.buffer.len() < HEADER_BYTES + length {
            return Ok(None);
        }
        let frame_type = self.buffer[4];
        let payload = self.buffer[HEADER_BYTES..HEADER_BYTES + length].to_vec();
        self.buffer.drain(..HEADER_BYTES + length);
        Ok(Some((frame_type, payload)))
    }

    fn finish_head(&mut self) -> Result<Vec<u8>, ProviderEvent> {
        let expected = self.head_expected.take().ok_or_else(|| {
            bridge_error(ErrorCategory::Protocol, "provider response head is invalid")
        })?;
        if self.head_data.len() != expected {
            return Err(bridge_error(
                ErrorCategory::Protocol,
                "provider response head is incomplete",
            ));
        }
        let data = std::mem::take(&mut self.head_data);
        build_response_head(&data)
    }

    fn next_bridge_chunk(
        &mut self,
        quantum: Duration,
        deadline: Option<Instant>,
        context: &ProviderContext,
    ) -> Result<Option<Vec<u8>>, ProviderEvent> {
        loop {
            check_live(context, deadline)?;
            if let Some((frame_type, payload)) = self.take_frame()? {
                match frame_type {
                    HEAD => {
                        if self.head_expected.is_some() || payload.len() < 4 {
                            return Err(bridge_error(
                                ErrorCategory::Protocol,
                                "provider response head is invalid",
                            ));
                        }
                        let total =
                            u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]])
                                as usize;
                        if total == 0 || total > MAX_METADATA_BYTES || payload.len() - 4 > total {
                            return Err(bridge_error(
                                ErrorCategory::Protocol,
                                "provider response head is invalid",
                            ));
                        }
                        self.head_expected = Some(total);
                        self.head_data = payload[4..].to_vec();
                        if self.head_data.len() == total {
                            return self.finish_head().map(Some);
                        }
                    }
                    HEAD_META => {
                        let Some(total) = self.head_expected else {
                            return Err(bridge_error(
                                ErrorCategory::Protocol,
                                "provider response head is invalid",
                            ));
                        };
                        if payload.len() > total - self.head_data.len() {
                            return Err(bridge_error(
                                ErrorCategory::Protocol,
                                "provider response head is invalid",
                            ));
                        }
                        self.head_data.extend_from_slice(&payload);
                        if self.head_data.len() == total {
                            return self.finish_head().map(Some);
                        }
                    }
                    DATA => {
                        if self.head_expected.is_some() {
                            return Err(bridge_error(
                                ErrorCategory::Protocol,
                                "provider response head is incomplete",
                            ));
                        }
                        if payload.is_empty() {
                            continue;
                        }
                        return Ok(Some(payload));
                    }
                    CLOSE => {
                        if self.head_expected.is_some() {
                            return Err(bridge_error(
                                ErrorCategory::Protocol,
                                "provider response head is incomplete",
                            ));
                        }
                        self.done = true;
                        return Ok(None);
                    }
                    ERROR => {
                        let code = serde_json::from_slice::<Value>(&payload)
                            .ok()
                            .and_then(|value| {
                                value.get("code").and_then(Value::as_str).map(str::to_owned)
                            })
                            .unwrap_or_else(|| "network".to_owned());
                        return Err(bridge_failure(&code));
                    }
                    _ => {
                        return Err(bridge_error(
                            ErrorCategory::Protocol,
                            "provider bridge frame type is invalid",
                        ));
                    }
                }
                continue;
            }
            let mut chunk = [0u8; 8192];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(bridge_error(
                        ErrorCategory::Protocol,
                        "provider bridge closed before response completed",
                    ));
                }
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                Err(error) if matches!(error.kind(), ErrorKind::Interrupted) => {}
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    std::thread::sleep(
                        quantum
                            .min(Duration::from_millis(10))
                            .max(Duration::from_millis(1)),
                    );
                    return Ok(Some(Vec::new()));
                }
                Err(_) => {
                    return Err(bridge_error(
                        ErrorCategory::Protocol,
                        "provider bridge read failed",
                    ));
                }
            }
        }
    }
}

impl ChunkSource for BridgeSource {
    fn next_chunk(
        &mut self,
        quantum: Duration,
        deadline: Option<Instant>,
        context: &ProviderContext,
    ) -> Result<Option<Vec<u8>>, ProviderEvent> {
        self.next_bridge_chunk(quantum, deadline, context)
    }
}

/// Performs a bounded metadata GET/POST through the Provider Bridge. Returns
/// `(status, body)` for 2xx/known statuses, or `None` for transport/protocol
/// failures so callers can follow existing discovery fallbacks.
pub(super) fn metadata_request(
    socket_path: &Path,
    request: &[u8],
    max_bytes: usize,
    deadline: Instant,
) -> Option<(u16, Vec<u8>)> {
    let boundary = request.windows(4).position(|bytes| bytes == b"\r\n\r\n")? + 4;
    let (head, body) = request.split_at(boundary);
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let quantum = Duration::from_millis(100);
    let mut source =
        spawn_bridge(socket_path, head, body, &context, Some(deadline), quantum).ok()?;
    let mut response = Vec::new();
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match source
            .next_chunk(remaining.min(quantum), Some(deadline), &context)
            .ok()?
        {
            Some(chunk) => {
                response.extend_from_slice(&chunk);
                if response.len() > MAX_RESPONSE_HEAD_BYTES + max_bytes {
                    return None;
                }
            }
            None => break,
        }
    }
    let boundary = response.windows(4).position(|bytes| bytes == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&response[..boundary]).ok()?;
    let status: u16 = head
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    if !(200..300).contains(&status) {
        return Some((status, Vec::new()));
    }
    let body = response[boundary + 4..].to_vec();
    (body.len() <= max_bytes).then_some((status, body))
}

pub(super) fn spawn_provider_bridge(
    socket_path: &Path,
    head: &[u8],
    body: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
    quantum: Duration,
) -> Result<BridgeSource, ProviderEvent> {
    spawn_bridge(socket_path, head, body, context, deadline, quantum)
}
