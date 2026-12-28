//! Transport-independent scoped HTTP/SSE profile for extension control.
//!
//! The caller supplies a [`Transport`] for loopback HTTP. This module owns
//! request construction, credential headers, capability gating, status
//! mapping, response bounds and projected SSE validation. It never adds a
//! bearer credential and never includes response bodies in errors.

use crate::{Error, schema};
use serde_json::Value;
use std::fmt;
use std::io::Read;

/// Default maximum projected event block size (128 KiB).
pub const MAX_EVENT_BYTES: usize = 131_072;
/// Maximum protocol frame, response and event block size (1 MiB).
pub const MAX_PROTOCOL_FRAME_BYTES: usize = 1_048_576;

/// HTTP method used by the scoped control endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// One complete request handed to an injected transport.
#[derive(Clone)]
pub struct Request {
    pub method: Method,
    /// Absolute URL on the normalized loopback base URL.
    pub url: String,
    /// Lower-case header names and values, including the scoped grant.
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl fmt::Debug for Request {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        formatter
            .debug_struct("Request")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &names)
            .field("body_bytes", &self.body.as_ref().map_or(0, Vec::len))
            .finish()
    }
}

/// A transport response with an optional streaming body.
pub struct Response {
    pub status: u16,
    pub body: Box<dyn Read>,
}

impl Response {
    pub fn new(status: u16, body: impl Read + 'static) -> Self {
        Self {
            status,
            body: Box::new(body),
        }
    }
}

/// Injectable loopback HTTP transport.
///
/// Implementations must use only the requested URL, must not follow
/// redirects or attach ambient credentials, must close the connection when
/// the body is dropped, and must report cancellation or timeouts as
/// [`Error::Interrupted`]. The client drops non-2xx bodies without reading.
pub trait Transport {
    fn send(&mut self, request: &Request) -> Result<Response, Error>;
}

impl<F> Transport for F
where
    F: FnMut(&Request) -> Result<Response, Error>,
{
    fn send(&mut self, request: &Request) -> Result<Response, Error> {
        self(request)
    }
}

/// Validated client configuration.
pub struct Options {
    pub base_url: String,
    pub grant: String,
    pub installation: String,
    /// Optional previously discovered capabilities, validated on construction.
    pub capabilities: Option<Value>,
    /// Bounds JSON responses and SSE event frames; defaults are 1 MiB and
    /// 128 KiB respectively when omitted.
    pub max_frame_bytes: Option<usize>,
}

impl Options {
    pub fn new(
        base_url: impl Into<String>,
        grant: impl Into<String>,
        installation: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            grant: grant.into(),
            installation: installation.into(),
            capabilities: None,
            max_frame_bytes: None,
        }
    }
}

/// Scoped extension-control client over an injected transport.
pub struct HttpClient<T> {
    transport: T,
    base_url: String,
    grant: String,
    installation: String,
    capabilities: Option<Value>,
    max_event_bytes: usize,
    max_response_bytes: usize,
}

impl<T: Transport> HttpClient<T> {
    pub fn new(transport: T, options: Options) -> Result<Self, Error> {
        let Options {
            base_url,
            grant,
            installation,
            capabilities,
            max_frame_bytes,
        } = options;
        let base_url = normalize_base_url(&base_url)?;
        if !valid_grant(&grant) || !valid_installation(&installation) {
            return Err(Error::Protocol);
        }
        let (max_event_bytes, max_response_bytes) = match max_frame_bytes {
            None => (MAX_EVENT_BYTES, MAX_PROTOCOL_FRAME_BYTES),
            Some(limit) if (1..=MAX_PROTOCOL_FRAME_BYTES).contains(&limit) => (limit, limit),
            Some(_) => return Err(Error::Protocol),
        };
        let capabilities = match capabilities {
            Some(value) => {
                schema::validate_discovery(&value)?;
                Some(value)
            }
            None => None,
        };
        Ok(Self {
            transport,
            base_url,
            grant,
            installation,
            capabilities,
            max_event_bytes,
            max_response_bytes,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn capabilities(&self) -> Option<&Value> {
        self.capabilities.as_ref()
    }

    fn require_feature(&self, feature: &str) -> Result<(), Error> {
        let features = self
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.get("features"))
            .and_then(Value::as_array)
            .ok_or(Error::Unsupported)?;
        if features
            .iter()
            .any(|enabled| enabled.as_str() == Some(feature))
        {
            Ok(())
        } else {
            Err(Error::Unsupported)
        }
    }

    fn request(
        &self,
        method: Method,
        path: &str,
        operation: Option<&str>,
        body: Option<Vec<u8>>,
    ) -> Result<Request, Error> {
        if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(Error::Protocol);
        }
        if body
            .as_ref()
            .is_some_and(|bytes| bytes.len() > MAX_PROTOCOL_FRAME_BYTES)
        {
            return Err(Error::Limit);
        }
        let mut headers = vec![
            ("x-nxa-grant".to_owned(), self.grant.clone()),
            ("x-nxa-installation".to_owned(), self.installation.clone()),
            ("content-type".to_owned(), "application/json".to_owned()),
        ];
        if let Some(operation) = operation {
            if operation
                .bytes()
                .any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
            {
                return Err(Error::Protocol);
            }
            headers.push(("x-nxa-operation".to_owned(), operation.to_owned()));
        }
        Ok(Request {
            method,
            url: format!("{}{}", self.base_url, path),
            headers,
            body,
        })
    }

    fn call(
        &mut self,
        method: Method,
        path: &str,
        operation: Option<&str>,
        body: Option<Vec<u8>>,
    ) -> Result<Value, Error> {
        let request = self.request(method, path, operation, body)?;
        let response = self.transport.send(&request).map_err(send_error)?;
        if !(200..300).contains(&response.status) {
            return Err(map_status(response.status));
        }
        let bytes = read_body(response.body, self.max_response_bytes)?;
        schema::parse(&bytes)
    }

    pub fn discover(&mut self) -> Result<Value, Error> {
        let value = self.call(Method::Get, "extensions/v1/capabilities", None, None)?;
        schema::validate_discovery(&value)?;
        self.capabilities = Some(value.clone());
        Ok(value)
    }

    pub fn create_session(&mut self, request: &Value, operation_id: &str) -> Result<Value, Error> {
        self.require_feature("session.create")?;
        schema::validate_create_request(request)?;
        let body = serde_json::to_vec(request).map_err(|_| Error::Protocol)?;
        let value = self.call(
            Method::Post,
            "extensions/v1/sessions",
            Some(operation_id),
            Some(body),
        )?;
        schema::validate_create_response(&value)?;
        Ok(value)
    }

    pub fn submit(
        &mut self,
        session: &str,
        request: &Value,
        operation_id: &str,
    ) -> Result<Value, Error> {
        self.require_feature("run.submit")?;
        schema::validate_submit_request(request)?;
        let body = serde_json::to_vec(request).map_err(|_| Error::Protocol)?;
        let path = format!("extensions/v1/sessions/{}/runs", encode_segment(session));
        let value = self.call(Method::Post, &path, Some(operation_id), Some(body))?;
        schema::validate_submit_response(&value)?;
        Ok(value)
    }

    pub fn snapshot(&mut self, session: &str, run: &str) -> Result<Value, Error> {
        self.require_feature("run.snapshot")?;
        let path = format!(
            "extensions/v1/sessions/{}/snapshot?run={}",
            encode_segment(session),
            encode_segment(run)
        );
        let mut candidate = self.call(Method::Get, &path, None, None)?;
        let object = candidate.as_object_mut().ok_or(Error::Protocol)?;
        if object
            .get("session")
            .is_some_and(|existing| existing != session)
        {
            return Err(Error::Protocol);
        }
        object.insert("session".to_owned(), Value::String(session.to_owned()));
        schema::validate_snapshot(&candidate)?;
        if candidate.get("run").and_then(Value::as_str) != Some(run) {
            return Err(Error::Protocol);
        }
        Ok(candidate)
    }

    pub fn cancel(&mut self, session: &str, run: &str, operation_id: &str) -> Result<(), Error> {
        self.require_feature("run.cancel")?;
        let path = format!(
            "extensions/v1/sessions/{}/runs/{}/cancel",
            encode_segment(session),
            encode_segment(run)
        );
        let value = self.call(
            Method::Post,
            &path,
            Some(operation_id),
            Some(b"{}".to_vec()),
        )?;
        schema::validate_cancel_response(&value)?;
        Ok(())
    }

    pub fn queue(
        &mut self,
        session: &str,
        request: &Value,
        submission_id: &str,
        operation_id: &str,
    ) -> Result<Value, Error> {
        self.require_feature("queue.add")?;
        schema::validate_submit_request(request)?;
        let mut body = request.clone();
        let object = body.as_object_mut().ok_or(Error::Protocol)?;
        object.insert("delivery".to_owned(), Value::String("queue".to_owned()));
        object.insert(
            "submission_id".to_owned(),
            Value::String(submission_id.to_owned()),
        );
        schema::validate_queue_request(&body)?;
        let bytes = serde_json::to_vec(&body).map_err(|_| Error::Protocol)?;
        let path = format!("extensions/v1/sessions/{}/runs", encode_segment(session));
        let value = self.call(Method::Post, &path, Some(operation_id), Some(bytes))?;
        schema::validate_queue_response(&value)?;
        Ok(value)
    }

    pub fn steer(
        &mut self,
        session: &str,
        run: &str,
        request: &Value,
        submission_id: &str,
        operation_id: &str,
    ) -> Result<Value, Error> {
        self.require_feature("run.steer")?;
        schema::validate_submit_request(request)?;
        let mut body = request.clone();
        let object = body.as_object_mut().ok_or(Error::Protocol)?;
        object.insert("delivery".to_owned(), Value::String("steer".to_owned()));
        object.insert(
            "submission_id".to_owned(),
            Value::String(submission_id.to_owned()),
        );
        object.insert("run".to_owned(), Value::String(run.to_owned()));
        schema::validate_steer_request(&body)?;
        let bytes = serde_json::to_vec(&body).map_err(|_| Error::Protocol)?;
        let path = format!("extensions/v1/sessions/{}/runs", encode_segment(session));
        let value = self.call(Method::Post, &path, Some(operation_id), Some(bytes))?;
        schema::validate_steer_response(&value)?;
        Ok(value)
    }

    pub fn restore(
        &mut self,
        session: &str,
        request: &Value,
        operation_id: &str,
    ) -> Result<Value, Error> {
        self.require_feature("session.restore")?;
        schema::validate_restore_request(request)?;
        let body = serde_json::to_vec(request).map_err(|_| Error::Protocol)?;
        let path = format!("extensions/v1/sessions/{}/restore", encode_segment(session));
        let value = self.call(Method::Post, &path, Some(operation_id), Some(body))?;
        schema::validate_restore_response(&value)?;
        Ok(value)
    }

    /// Observe projected events until the validated terminal event.
    ///
    /// The callback borrows each validated event; returning an
    /// error stops observation and propagates that error. Stream read errors
    /// map to [`Error::Interrupted`]. The terminal event is also delivered to
    /// the callback before it is returned.
    pub fn observe<F>(&mut self, session: &str, run: &str, mut on_event: F) -> Result<Value, Error>
    where
        F: FnMut(&Value) -> Result<(), Error>,
    {
        self.require_feature("run.observe")?;
        let expected_epoch = self
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.get("epoch"))
            .cloned()
            .ok_or(Error::Protocol)?;
        let path = format!(
            "extensions/v1/sessions/{}/runs/{}/events",
            encode_segment(session),
            encode_segment(run)
        );
        let request = self.request(Method::Get, &path, None, None)?;
        let response = self.transport.send(&request).map_err(send_error)?;
        if !(200..300).contains(&response.status) {
            return Err(map_status(response.status));
        }
        let max_event_bytes = self.max_event_bytes;
        let events = sse(
            ReadChunks {
                reader: response.body,
            },
            max_event_bytes,
        );
        let mut expected_cursor: u64 = 0;
        let mut previous_source: Option<i64> = None;
        let mut terminal: Option<Value> = None;
        for item in events {
            let event = item?;
            schema::validate_projected_event(&event)?;
            let object = event.as_object().ok_or(Error::Protocol)?;
            if object.get("epoch") != Some(&expected_epoch) {
                return Err(Error::Protocol);
            }
            if object.get("session").and_then(Value::as_str) != Some(session) {
                return Err(Error::Protocol);
            }
            if object.get("run").and_then(Value::as_str) != Some(run) {
                return Err(Error::Protocol);
            }
            if object.get("cursor").and_then(Value::as_u64) != Some(expected_cursor) {
                return Err(Error::Protocol);
            }
            let source = object
                .get("source_sequence")
                .and_then(Value::as_i64)
                .ok_or(Error::Protocol)?;
            let kind = object
                .get("kind")
                .and_then(Value::as_str)
                .ok_or(Error::Protocol)?;
            let sequence_valid = match previous_source {
                None => source == 0 && kind == "run.started",
                Some(previous) => source > previous && kind != "run.started",
            };
            if !sequence_valid {
                return Err(Error::Protocol);
            }
            let terminal_flag = object
                .get("terminal")
                .and_then(Value::as_bool)
                .ok_or(Error::Protocol)?;
            if terminal_flag != (kind == "run.finished") {
                return Err(Error::Protocol);
            }
            previous_source = Some(source);
            expected_cursor = expected_cursor.checked_add(1).ok_or(Error::Limit)?;
            on_event(&event)?;
            if terminal_flag {
                terminal = Some(event);
                break;
            }
        }
        terminal.ok_or(Error::Protocol)
    }
}

fn normalize_base_url(input: &str) -> Result<String, Error> {
    let normalized = if input.ends_with('/') {
        input.to_owned()
    } else {
        format!("{input}/")
    };
    if normalized
        .bytes()
        .any(|byte| byte.is_ascii_control() || byte == b' ')
    {
        return Err(Error::Protocol);
    }
    let rest = normalized.strip_prefix("http://").ok_or(Error::Protocol)?;
    let authority_end = rest.find('/').ok_or(Error::Protocol)?;
    let authority = &rest[..authority_end];
    let path = &rest[authority_end..];
    if path.bytes().any(|byte| matches!(byte, b'?' | b'#')) {
        return Err(Error::Protocol);
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host != "127.0.0.1" && host != "localhost" {
        return Err(Error::Protocol);
    }
    if let Some(port) = port {
        if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Error::Protocol);
        }
        let port: u32 = port.parse().map_err(|_| Error::Protocol)?;
        if !(1..=65535).contains(&port) {
            return Err(Error::Protocol);
        }
    }
    Ok(normalized)
}

fn valid_grant(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_installation(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn encode_segment(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push('%');
            output.push(HEX[(byte >> 4) as usize] as char);
            output.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    output
}

fn map_status(status: u16) -> Error {
    match status {
        401 | 403 | 409 => Error::Rejected,
        404 => Error::Unsupported,
        429 => Error::Limit,
        _ => Error::Protocol,
    }
}

fn send_error(error: Error) -> Error {
    match error {
        Error::Io(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::Interrupted
                    | std::io::ErrorKind::WouldBlock
            ) =>
        {
            Error::Interrupted
        }
        Error::Io(_) => Error::Protocol,
        other => other,
    }
}

fn read_body(mut reader: Box<dyn Read>, max: usize) -> Result<Vec<u8>, Error> {
    let mut body = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(body),
            Ok(count) => {
                if body.len().saturating_add(count) > max {
                    return Err(Error::Limit);
                }
                body.extend_from_slice(&chunk[..count]);
            }
            Err(_) => return Err(Error::Protocol),
        }
    }
}

struct ReadChunks {
    reader: Box<dyn Read>,
}

impl Iterator for ReadChunks {
    type Item = Result<Vec<u8>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut chunk = [0u8; 4096];
        match self.reader.read(&mut chunk) {
            Ok(0) => None,
            Ok(count) => Some(Ok(chunk[..count].to_vec())),
            Err(_) => Some(Err(Error::Interrupted)),
        }
    }
}

/// Bounded SSE parser yielding strict JSON event values.
pub struct Sse<I> {
    chunks: I,
    max_event_bytes: usize,
    buffer: Vec<u8>,
    done: bool,
}

impl<I> Sse<I> {
    pub fn new(chunks: I, max_event_bytes: usize) -> Self {
        Self {
            chunks,
            max_event_bytes: max_event_bytes.min(MAX_PROTOCOL_FRAME_BYTES),
            buffer: Vec::new(),
            done: false,
        }
    }
}

/// Parse SSE event blocks from byte chunks, rejecting malformed, duplicate-key
/// or oversized events.
pub fn sse<I>(chunks: I, max_event_bytes: usize) -> Sse<I::IntoIter>
where
    I: IntoIterator<Item = Result<Vec<u8>, Error>>,
{
    Sse::new(chunks.into_iter(), max_event_bytes)
}

impl<I> Iterator for Sse<I>
where
    I: Iterator<Item = Result<Vec<u8>, Error>>,
{
    type Item = Result<Value, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.done {
                return None;
            }
            if let Some((start, length)) = find_delimiter(&self.buffer) {
                let outcome = decode_block(&self.buffer[..start], self.max_event_bytes);
                self.buffer.drain(..start + length);
                match outcome {
                    Ok(Some(value)) => return Some(Ok(value)),
                    Ok(None) => continue,
                    Err(error) => {
                        self.done = true;
                        return Some(Err(error));
                    }
                }
            }
            if self
                .buffer
                .len()
                .saturating_sub(pending_delimiter_bytes(&self.buffer))
                > self.max_event_bytes
            {
                self.done = true;
                return Some(Err(Error::Limit));
            }
            match self.chunks.next() {
                Some(Ok(chunk)) => {
                    self.buffer.extend_from_slice(&chunk);
                    if check_utf8(&self.buffer).is_err() {
                        self.done = true;
                        return Some(Err(Error::Protocol));
                    }
                }
                Some(Err(error)) => {
                    self.done = true;
                    return Some(Err(error));
                }
                None => {
                    self.done = true;
                    let leftover = match std::str::from_utf8(&self.buffer) {
                        Ok(text) => text,
                        Err(_) => return Some(Err(Error::Protocol)),
                    };
                    if leftover.trim().is_empty() {
                        return None;
                    }
                    return Some(Err(Error::Protocol));
                }
            }
        }
    }
}

fn check_utf8(bytes: &[u8]) -> Result<(), ()> {
    match std::str::from_utf8(bytes) {
        Ok(_) => Ok(()),
        Err(error) if error.error_len().is_none() => Ok(()),
        Err(_) => Err(()),
    }
}

fn find_delimiter(buffer: &[u8]) -> Option<(usize, usize)> {
    for index in 0..buffer.len() {
        match buffer[index] {
            b'\n' => {
                if buffer.get(index + 1) == Some(&b'\n') {
                    return Some((index, 2));
                }
                if buffer.get(index + 1) == Some(&b'\r') && buffer.get(index + 2) == Some(&b'\n') {
                    return Some((index, 3));
                }
            }
            b'\r' => {
                if buffer.get(index + 1) != Some(&b'\n') {
                    continue;
                }
                if buffer.get(index + 2) == Some(&b'\n') {
                    return Some((index, 3));
                }
                if buffer.get(index + 2) == Some(&b'\r') && buffer.get(index + 3) == Some(&b'\n') {
                    return Some((index, 4));
                }
            }
            _ => {}
        }
    }
    None
}

const DELIMITER_PREFIXES: [&[u8]; 5] = [b"\n", b"\n\r", b"\r", b"\r\n", b"\r\n\r"];

fn pending_delimiter_bytes(buffer: &[u8]) -> usize {
    let maximum = buffer.len().min(3);
    for length in (1..=maximum).rev() {
        let suffix = &buffer[buffer.len() - length..];
        if DELIMITER_PREFIXES.contains(&suffix) {
            return length;
        }
    }
    0
}

fn decode_block(block: &[u8], limit: usize) -> Result<Option<Value>, Error> {
    if block.len() > limit {
        return Err(Error::Limit);
    }
    let text = std::str::from_utf8(block).map_err(|_| Error::Protocol)?;
    let mut data = Vec::new();
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        let line = if lines.peek().is_some() {
            line.strip_suffix('\r').unwrap_or(line)
        } else {
            line
        };
        if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.trim_start());
        }
    }
    if data.is_empty() {
        return Ok(None);
    }
    let data = data.join("\n");
    if data.is_empty() {
        return Ok(None);
    }
    schema::parse(data.as_bytes()).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io::{self, Cursor, Read};
    use std::rc::Rc;

    fn grant() -> String {
        "b".repeat(64)
    }

    fn installation() -> String {
        "a".repeat(64)
    }

    fn discovery() -> Value {
        json!({
            "protocol": {"min": 1, "max": 1},
            "features": [
                "session.create", "run.submit", "run.cancel", "run.snapshot",
                "run.observe", "queue.add", "run.steer", "session.restore"
            ],
            "models": ["m"],
            "read_only": true,
            "limits": {"max_sessions": 1, "max_runs": 2, "accepted_runs": 0},
            "epoch": 1
        })
    }

    fn options() -> Options {
        Options::new("http://127.0.0.1:8471/", grant(), installation())
    }

    fn json_response(status: u16, value: &Value) -> Result<Response, Error> {
        Ok(Response::new(
            status,
            Cursor::new(serde_json::to_vec(value).map_err(|_| Error::Protocol)?),
        ))
    }

    fn raw_response(status: u16, body: Vec<u8>) -> Result<Response, Error> {
        Ok(Response::new(status, Cursor::new(body)))
    }

    struct Chunks(VecDeque<Vec<u8>>);

    impl Chunks {
        fn new(parts: Vec<Vec<u8>>) -> Self {
            Self(parts.into())
        }
    }

    impl Read for Chunks {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            loop {
                let Some(front) = self.0.front_mut() else {
                    return Ok(0);
                };
                if front.is_empty() {
                    self.0.pop_front();
                    continue;
                }
                let count = front.len().min(buffer.len());
                buffer[..count].copy_from_slice(&front[..count]);
                front.drain(..count);
                return Ok(count);
            }
        }
    }

    fn sse_response(parts: Vec<Vec<u8>>) -> Result<Response, Error> {
        Ok(Response::new(200, Chunks::new(parts)))
    }

    struct ErrorReader;

    impl Read for ErrorReader {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("secret-transport-error"))
        }
    }

    struct PanicReader;

    impl Read for PanicReader {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            panic!("non-2xx response body must not be read");
        }
    }

    struct FakeTransport {
        requests: Rc<RefCell<Vec<Request>>>,
        responses: VecDeque<Result<Response, Error>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<Response, Error>>) -> (Self, Rc<RefCell<Vec<Request>>>) {
            let requests = Rc::new(RefCell::new(Vec::new()));
            (
                Self {
                    requests: Rc::clone(&requests),
                    responses: responses.into(),
                },
                requests,
            )
        }
    }

    impl Transport for FakeTransport {
        fn send(&mut self, request: &Request) -> Result<Response, Error> {
            self.requests.borrow_mut().push(request.clone());
            self.responses
                .pop_front()
                .unwrap_or_else(|| panic!("unexpected request: {}", request.url))
        }
    }

    fn kind(error: &Error) -> &'static str {
        match error {
            Error::Protocol => "protocol",
            Error::Unsupported => "unsupported",
            Error::Interrupted => "interrupted",
            Error::Rejected => "rejected",
            Error::Limit => "limit",
            Error::Io(_) => "io",
        }
    }

    fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
        request
            .headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn request_json(request: &Request) -> Value {
        crate::schema::parse(request.body.as_ref().expect("body")).expect("valid request JSON")
    }

    fn bytes(text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    #[test]
    fn constructor_validates_options_and_requires_capabilities() {
        for (base_url, grant_value, installation_value, max_frame_bytes) in [
            ("https://127.0.0.1:8471/", grant(), installation(), None),
            ("http://example.com:8471/", grant(), installation(), None),
            ("http://localhost.evil:8471/", grant(), installation(), None),
            (
                "http://127.0.0.1:8471/?query/",
                grant(),
                installation(),
                None,
            ),
            (
                "http://127.0.0.1:8471/",
                "A".repeat(64),
                installation(),
                None,
            ),
            (
                "http://127.0.0.1:8471/",
                "b".repeat(63),
                installation(),
                None,
            ),
            ("http://127.0.0.1:8471/", grant(), "a".repeat(63), None),
            ("http://127.0.0.1:8471/", grant(), "g".repeat(64), None),
            ("http://127.0.0.1:8471/", grant(), installation(), Some(0)),
            (
                "http://127.0.0.1:8471/",
                grant(),
                installation(),
                Some(1_048_577),
            ),
        ] {
            let mut options = Options::new(base_url, grant_value, installation_value);
            options.max_frame_bytes = max_frame_bytes;
            let (transport, _) = FakeTransport::new(vec![]);
            assert!(matches!(
                HttpClient::new(transport, options),
                Err(Error::Protocol)
            ));
        }

        let (transport, requests) = FakeTransport::new(vec![]);
        let mut client = HttpClient::new(
            transport,
            Options::new("http://127.0.0.1:8471", grant(), installation()),
        )
        .expect("valid options");
        assert_eq!(client.base_url(), "http://127.0.0.1:8471/");
        assert!(client.capabilities().is_none());
        assert!(matches!(
            client.create_session(&json!({"provider": "mock", "model": "m"}), "op"),
            Err(Error::Unsupported)
        ));
        assert!(matches!(
            client.submit("s", &json!({"input": "hello"}), "op"),
            Err(Error::Unsupported)
        ));
        assert!(matches!(client.snapshot("s", "r"), Err(Error::Unsupported)));
        assert!(matches!(
            client.cancel("s", "r", "op"),
            Err(Error::Unsupported)
        ));
        assert!(matches!(
            client.queue("s", &json!({"input": "hello"}), "q", "op"),
            Err(Error::Unsupported)
        ));
        assert!(matches!(
            client.steer("s", "r", &json!({"input": "hello"}), "q", "op"),
            Err(Error::Unsupported)
        ));
        assert!(matches!(
            client.restore("s", &json!({"provider": "mock", "model": "m"}), "op"),
            Err(Error::Unsupported)
        ));
        assert!(matches!(
            client.observe("s", "r", |_| Ok(())),
            Err(Error::Unsupported)
        ));
        assert!(requests.borrow().is_empty());

        let mut bad_capabilities = options();
        bad_capabilities.capabilities = Some(json!({
            "protocol": {"min": 2, "max": 2},
            "features": [],
            "models": [],
            "read_only": true,
            "limits": {"max_sessions": 1, "max_runs": 1, "accepted_runs": 0},
            "epoch": 1
        }));
        let (transport, _) = FakeTransport::new(vec![]);
        assert!(matches!(
            HttpClient::new(transport, bad_capabilities),
            Err(Error::Protocol)
        ));
    }

    #[test]
    fn closed_endpoints_use_scoped_headers_and_closed_bodies() {
        let snapshot_value = json!({
            "run": "run-1",
            "lifecycle": "finalized",
            "outcome": "completed",
            "last_sequence": 4,
            "content_truncated": false,
            "pending_approvals": [],
            "known_outcomes": []
        });
        let (transport, requests) = FakeTransport::new(vec![
            json_response(200, &discovery()),
            json_response(201, &json!({"session": "session-one"})),
            json_response(201, &json!({"reply": "accepted", "run": "run-1"})),
            json_response(200, &snapshot_value),
            json_response(200, &json!({"reply": "accepted", "run": "run-1"})),
            json_response(202, &json!({"reply": "queued", "id": "queue-1"})),
            json_response(202, &json!({"reply": "steering", "id": "steer-1"})),
            json_response(200, &json!({"session": "saved-one", "restored": true})),
        ]);
        let mut client = HttpClient::new(transport, options()).expect("client");

        let discovered = discovery();
        assert_eq!(client.discover().expect("discover"), discovered);
        assert_eq!(client.capabilities(), Some(&discovered));
        assert_eq!(
            client
                .create_session(&json!({"provider": "mock", "model": "m"}), "create-1")
                .expect("create"),
            json!({"session": "session-one"})
        );
        assert_eq!(
            client
                .submit(
                    "session-one",
                    &json!({"input": "hello", "profile": "extension"}),
                    "submit-1"
                )
                .expect("submit"),
            json!({"reply": "accepted", "run": "run-1"})
        );
        let snapshot = client.snapshot("session-one", "run-1").expect("snapshot");
        assert_eq!(snapshot["session"], "session-one");
        assert_eq!(snapshot["outcome"], "completed");
        client
            .cancel("session-one", "run-1", "cancel-1")
            .expect("cancel");
        assert_eq!(
            client
                .queue(
                    "session-one",
                    &json!({"input": "queued"}),
                    "queue-1",
                    "queue-op"
                )
                .expect("queue"),
            json!({"reply": "queued", "id": "queue-1"})
        );
        assert_eq!(
            client
                .steer(
                    "session-one",
                    "run-1",
                    &json!({"input": "adjust"}),
                    "steer-1",
                    "steer-op"
                )
                .expect("steer"),
            json!({"reply": "steering", "id": "steer-1"})
        );
        assert_eq!(
            client
                .restore(
                    "saved-one",
                    &json!({"provider": "mock", "model": "m"}),
                    "restore-op"
                )
                .expect("restore"),
            json!({"session": "saved-one", "restored": true})
        );

        let requests = requests.borrow();
        assert_eq!(
            requests
                .iter()
                .map(|request| (request.method, request.url.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (
                    Method::Get,
                    "http://127.0.0.1:8471/extensions/v1/capabilities"
                ),
                (Method::Post, "http://127.0.0.1:8471/extensions/v1/sessions"),
                (
                    Method::Post,
                    "http://127.0.0.1:8471/extensions/v1/sessions/session-one/runs"
                ),
                (
                    Method::Get,
                    "http://127.0.0.1:8471/extensions/v1/sessions/session-one/snapshot?run=run-1"
                ),
                (
                    Method::Post,
                    "http://127.0.0.1:8471/extensions/v1/sessions/session-one/runs/run-1/cancel"
                ),
                (
                    Method::Post,
                    "http://127.0.0.1:8471/extensions/v1/sessions/session-one/runs"
                ),
                (
                    Method::Post,
                    "http://127.0.0.1:8471/extensions/v1/sessions/session-one/runs"
                ),
                (
                    Method::Post,
                    "http://127.0.0.1:8471/extensions/v1/sessions/saved-one/restore"
                ),
            ]
        );
        for request in requests.iter() {
            assert_eq!(header(request, "x-nxa-grant"), Some(grant().as_str()));
            assert_eq!(
                header(request, "x-nxa-installation"),
                Some(installation().as_str())
            );
            assert_eq!(header(request, "content-type"), Some("application/json"));
            assert_eq!(header(request, "authorization"), None);
        }
        assert_eq!(header(&requests[0], "x-nxa-operation"), None);
        assert_eq!(header(&requests[0], "x-nxa-operation"), None);
        assert_eq!(header(&requests[1], "x-nxa-operation"), Some("create-1"));
        assert_eq!(header(&requests[2], "x-nxa-operation"), Some("submit-1"));
        assert_eq!(header(&requests[3], "x-nxa-operation"), None);
        assert_eq!(header(&requests[4], "x-nxa-operation"), Some("cancel-1"));
        assert_eq!(header(&requests[5], "x-nxa-operation"), Some("queue-op"));
        assert_eq!(header(&requests[6], "x-nxa-operation"), Some("steer-op"));
        assert_eq!(header(&requests[7], "x-nxa-operation"), Some("restore-op"));
        assert!(requests[0].body.is_none());
        assert_eq!(
            request_json(&requests[1]),
            json!({"provider": "mock", "model": "m"})
        );
        assert_eq!(
            request_json(&requests[2]),
            json!({"input": "hello", "profile": "extension"})
        );
        assert!(requests[3].body.is_none());
        assert_eq!(request_json(&requests[4]), json!({}));
        assert_eq!(
            request_json(&requests[5]),
            json!({"input": "queued", "delivery": "queue", "submission_id": "queue-1"})
        );
        assert_eq!(
            request_json(&requests[6]),
            json!({
                "input": "adjust",
                "delivery": "steer",
                "submission_id": "steer-1",
                "run": "run-1"
            })
        );
        assert_eq!(
            request_json(&requests[7]),
            json!({"provider": "mock", "model": "m"})
        );
    }

    #[test]
    fn invalid_requests_and_missing_features_fail_before_send() {
        let mut configured = options();
        configured.capabilities = Some(discovery());
        let (transport, requests) = FakeTransport::new(vec![]);
        let mut client = HttpClient::new(transport, configured).expect("client");
        assert!(matches!(
            client.create_session(
                &json!({"provider": "mock", "model": "m", "mode": "auto"}),
                "op"
            ),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            client.submit("s", &json!({"input": "hello", "mode": "auto"}), "op"),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            client.queue("s", &json!({"input": "hello", "mode": "auto"}), "q", "op"),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            client.steer(
                "s",
                "r",
                &json!({"input": "hello", "mode": "auto"}),
                "q",
                "op"
            ),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            client.restore(
                "s",
                &json!({"provider": "mock", "model": "m", "mode": "auto"}),
                "op"
            ),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            client.create_session(&json!({"provider": "mock", "model": "m"}), "bad\nop"),
            Err(Error::Protocol)
        ));
        assert!(requests.borrow().is_empty());

        let partial = {
            let mut value = discovery();
            value["features"] = json!(["run.snapshot", "future.operation"]);
            value
        };
        let mut configured = options();
        configured.capabilities = Some(partial);
        let (transport, requests) = FakeTransport::new(vec![json_response(200, &discovery())]);
        let mut client = HttpClient::new(transport, configured).expect("client");
        assert!(matches!(
            client.submit("s", &json!({"input": "hello"}), "op"),
            Err(Error::Unsupported)
        ));
        assert!(requests.borrow().is_empty());
        assert!(client.discover().is_ok());
        assert_eq!(requests.borrow().len(), 1);

        let mut configured = options();
        configured.capabilities = Some(json!({
            "protocol": {"min": 2, "max": 2},
            "features": [],
            "models": ["m"],
            "read_only": true,
            "limits": {"max_sessions": 1, "max_runs": 2, "accepted_runs": 0},
            "epoch": 1
        }));
        let (transport, _) = FakeTransport::new(vec![]);
        assert!(matches!(
            HttpClient::new(transport, configured),
            Err(Error::Protocol)
        ));

        let (transport, requests) = FakeTransport::new(vec![json_response(
            200,
            &json!({
                "protocol": {"min": 2, "max": 2},
                "features": [],
                "models": ["m"],
                "read_only": true,
                "limits": {"max_sessions": 1, "max_runs": 2, "accepted_runs": 0},
                "epoch": 1
            }),
        )]);
        let mut client = HttpClient::new(transport, options()).expect("client");
        assert!(matches!(client.discover(), Err(Error::Protocol)));
        assert!(client.capabilities().is_none());
        assert_eq!(requests.borrow().len(), 1);
    }

    #[test]
    fn status_and_transport_errors_are_safe() {
        for (status, expected) in [
            (400, "protocol"),
            (401, "rejected"),
            (403, "rejected"),
            (404, "unsupported"),
            (409, "rejected"),
            (429, "limit"),
            (302, "protocol"),
            (503, "protocol"),
        ] {
            let mut configured = options();
            configured.capabilities = Some(discovery());
            let (transport, _) = FakeTransport::new(vec![raw_response(
                status,
                br#"{"error":"secret-body"}"#.to_vec(),
            )]);
            let mut client = HttpClient::new(transport, configured).expect("client");
            let error = client
                .create_session(&json!({"provider": "mock", "model": "m"}), "op")
                .expect_err("status must fail");
            assert_eq!(kind(&error), expected);
            assert!(!format!("{error}").contains("secret-body"));
        }

        let mut configured = options();
        configured.capabilities = Some(discovery());
        let (transport, _) = FakeTransport::new(vec![Ok(Response::new(403, PanicReader))]);
        let mut client = HttpClient::new(transport, configured).expect("client");
        assert_eq!(
            kind(
                &client
                    .create_session(&json!({"provider": "mock", "model": "m"}), "op")
                    .expect_err("forbidden")
            ),
            "rejected"
        );

        for (error, expected) in [
            (
                Error::Io(io::Error::other("secret-transport-error")),
                "protocol",
            ),
            (
                Error::Io(io::Error::new(io::ErrorKind::TimedOut, "timeout")),
                "interrupted",
            ),
            (Error::Interrupted, "interrupted"),
        ] {
            let mut configured = options();
            configured.capabilities = Some(discovery());
            let (transport, _) = FakeTransport::new(vec![Err(error)]);
            let mut client = HttpClient::new(transport, configured).expect("client");
            let error = client
                .create_session(&json!({"provider": "mock", "model": "m"}), "op")
                .expect_err("transport failure");
            assert_eq!(kind(&error), expected);
            assert!(!format!("{error}").contains("secret-transport-error"));
        }

        for (response, expected) in [
            (Ok(Response::new(201, ErrorReader)), "protocol"),
            (
                raw_response(201, b"{\"session\":\"a\",\"session\":\"b\"}".to_vec()),
                "protocol",
            ),
            (
                raw_response(201, b"{\"session\":\"a\"} trailing".to_vec()),
                "protocol",
            ),
            (
                raw_response(201, b"{\"session\":\"\xff\"}".to_vec()),
                "protocol",
            ),
        ] {
            let mut configured = options();
            configured.capabilities = Some(discovery());
            let (transport, _) = FakeTransport::new(vec![response]);
            let mut client = HttpClient::new(transport, configured).expect("client");
            let error = client
                .create_session(&json!({"provider": "mock", "model": "m"}), "op")
                .expect_err("bad response");
            assert_eq!(kind(&error), expected);
        }
    }

    #[test]
    fn snapshot_binds_identity_and_encodes_path_segments() {
        let mut snapshot = json!({
            "run": "run-1",
            "lifecycle": "finalized",
            "outcome": "completed",
            "last_sequence": 4,
            "content_truncated": false,
            "pending_approvals": [],
            "known_outcomes": []
        });
        let mut wrong_run = snapshot.clone();
        wrong_run["run"] = json!("run-2");
        let mut wrong_session = snapshot.clone();
        wrong_session["session"] = json!("session-two");
        let mut wrong_semantics = snapshot.clone();
        wrong_semantics["lifecycle"] = json!("active");
        let mut missing = snapshot.clone();
        missing.as_object_mut().expect("object").remove("lifecycle");

        for value in [
            wrong_run,
            wrong_session,
            wrong_semantics,
            missing,
            json!([]),
        ] {
            let mut configured = options();
            configured.capabilities = Some(discovery());
            let (transport, _) = FakeTransport::new(vec![json_response(200, &value)]);
            let mut client = HttpClient::new(transport, configured).expect("client");
            assert!(matches!(
                client.snapshot("session-one", "run-1"),
                Err(Error::Protocol)
            ));
        }

        let mut configured = options();
        configured.capabilities = Some(discovery());
        snapshot["run"] = json!("run#1");
        let (transport, requests) = FakeTransport::new(vec![json_response(200, &snapshot)]);
        let mut client = HttpClient::new(transport, configured).expect("client");
        for invalid in ["", ".", ".."] {
            assert!(matches!(
                client.snapshot(invalid, "run#1"),
                Err(Error::Protocol)
            ));
        }
        let value = client.snapshot("sess/one two?", "run#1").expect("snapshot");
        assert_eq!(value["session"], "sess/one two?");
        assert_eq!(
            requests.borrow()[0].url,
            "http://127.0.0.1:8471/extensions/v1/sessions/sess%2Fone%20two%3F/snapshot?run=run%231"
        );
    }

    #[test]
    fn response_frame_limit_is_exact() {
        let snapshot = json!({
            "run": "run-1",
            "lifecycle": "finalized",
            "outcome": "completed",
            "last_sequence": 4,
            "content_truncated": false,
            "pending_approvals": [],
            "known_outcomes": []
        });
        let encoded = serde_json::to_vec(&snapshot).expect("encode");
        let max = encoded.len();
        for (limit, expected) in [(max, "ok"), (max - 1, "limit")] {
            let mut configured = options();
            configured.capabilities = Some(discovery());
            configured.max_frame_bytes = Some(limit);
            let (transport, _) = FakeTransport::new(vec![raw_response(200, encoded.clone())]);
            let mut client = HttpClient::new(transport, configured).expect("client");
            let result = client.snapshot("session-one", "run-1");
            if expected == "ok" {
                assert_eq!(result.expect("within limit")["session"], "session-one");
            } else {
                assert_eq!(kind(&result.expect_err("over limit")), "limit");
            }
        }
    }

    fn run_sse(parts: Vec<Vec<u8>>, limit: usize) -> Result<Vec<Value>, Error> {
        sse(parts.into_iter().map(Ok::<_, Error>), limit).collect()
    }

    #[test]
    fn sse_parser_handles_split_coalesced_and_rejects_bad_input() {
        let stream = "data: {\"a\":1}\n\n: ping\n\ndata: {\"b\":\"中\"}\n\n";
        let middle = stream.find('中').expect("multibyte") + 1;
        let parts = vec![
            stream.as_bytes()[..middle].to_vec(),
            stream.as_bytes()[middle..].to_vec(),
        ];
        assert_eq!(
            run_sse(parts, MAX_EVENT_BYTES).expect("events"),
            vec![json!({"a": 1}), json!({"b": "中"})]
        );
        assert_eq!(
            run_sse(
                vec![bytes("data: {\"a\":\r\ndata: 1}\r\n\r\n")],
                MAX_EVENT_BYTES
            )
            .expect("multiline"),
            vec![json!({"a": 1})]
        );
        assert_eq!(
            run_sse(
                vec![bytes(": ping\n\ndata:\n\ndata: \n\n  \r\n")],
                MAX_EVENT_BYTES
            )
            .expect("comments"),
            Vec::<Value>::new()
        );
        for parts in [
            vec![bytes("data: nope\n\n")],
            vec![bytes("data: {\"a\":1,\"a\":2}\n\n")],
            vec![vec![b'd', b'a', b't', b'a', b':', b' ', 0xff, b'\n', b'\n']],
            vec![bytes("data: {\"a\":1}")],
            vec![bytes("trailing")],
            vec![bytes("data: {\"a\":1}\n")],
        ] {
            assert_eq!(
                kind(&run_sse(parts, MAX_EVENT_BYTES).expect_err("malformed")),
                "protocol"
            );
        }
        assert_eq!(
            kind(&run_sse(vec![vec![b'x'; 100]], 20).expect_err("limit")),
            "limit"
        );
        let error = sse(
            vec![
                Ok::<_, Error>(bytes("data: {\"a\":1}\n\n")),
                Err(Error::Interrupted),
            ],
            MAX_EVENT_BYTES,
        )
        .collect::<Result<Vec<_>, _>>()
        .expect_err("chunk error");
        assert_eq!(kind(&error), "interrupted");
    }

    #[test]
    fn sse_byte_limit_is_independent_of_chunk_boundaries() {
        for block in [
            b"data: {\"a\":1}".as_slice(),
            b"data: {\"a\":\r\ndata: 1}".as_slice(),
        ] {
            for ending in [
                b"\n\n".as_slice(),
                b"\n\r\n".as_slice(),
                b"\r\n\n".as_slice(),
                b"\r\n\r\n".as_slice(),
            ] {
                let mut frame = block.to_vec();
                frame.extend_from_slice(ending);
                for split in 1..frame.len() {
                    let parts = vec![frame[..split].to_vec(), frame[split..].to_vec()];
                    assert_eq!(
                        run_sse(parts.clone(), block.len()).expect("exact limit"),
                        vec![json!({"a": 1})]
                    );
                    assert_eq!(
                        kind(&run_sse(parts, block.len() - 1).expect_err("over limit")),
                        "limit"
                    );
                }
            }
        }
        let oversized = b"data: {\"a\":10}\n\n";
        for split in 1..oversized.len() {
            let parts = vec![oversized[..split].to_vec(), oversized[split..].to_vec()];
            assert_eq!(
                kind(&run_sse(parts, oversized.len() - 3).expect_err("over limit")),
                "limit"
            );
        }
    }

    fn projected_started() -> Value {
        json!({
            "epoch": 1, "session": "session-one", "run": "run-1", "cursor": 0,
            "source_sequence": 0, "kind": "run.started", "terminal": false,
            "detail": {"request": "request-one"}
        })
    }

    fn projected_usage(cursor: u64, source: i64) -> Value {
        json!({
            "epoch": 1, "session": "session-one", "run": "run-1", "cursor": cursor,
            "source_sequence": source, "kind": "usage.updated", "terminal": false,
            "detail": {
                "input": 2, "output": 2, "cache_read": null, "cache_write": null,
                "finality": "provisional"
            }
        })
    }

    fn projected_finished(cursor: u64, source: i64) -> Value {
        json!({
            "epoch": 1, "session": "session-one", "run": "run-1", "cursor": cursor,
            "source_sequence": source, "kind": "run.finished", "terminal": true,
            "detail": {"outcome": "completed", "persistence": "ephemeral", "error": null}
        })
    }

    fn event_frame(value: &Value) -> Vec<u8> {
        bytes(&format!(
            "data: {}\n\n",
            serde_json::to_string(value).expect("encode event")
        ))
    }

    fn observing_client(
        responses: Vec<Result<Response, Error>>,
    ) -> (HttpClient<FakeTransport>, Rc<RefCell<Vec<Request>>>) {
        let mut configured = options();
        configured.capabilities = Some(discovery());
        let (transport, requests) = FakeTransport::new(responses);
        let client = HttpClient::new(transport, configured).expect("client");
        (client, requests)
    }

    #[test]
    fn observe_streams_projected_events_and_requires_terminal() {
        let first = serde_json::to_string(&projected_started()).expect("encode");
        let usage = serde_json::to_string(&projected_usage(1, 4)).expect("encode");
        let finished = serde_json::to_string(&projected_finished(2, 5)).expect("encode");
        let parts = vec![
            bytes(&format!("data: {}", &first[..23])),
            bytes(&format!("{}\n\n: ping\n\n", &first[23..])),
            bytes(&format!("data: {usage}\n\n")),
            bytes(&format!("data: {}", &finished[..40])),
            bytes(&format!("{}\n\n", &finished[40..])),
        ];
        let (mut client, requests) = observing_client(vec![sse_response(parts)]);
        let mut seen_cursors = Vec::new();
        let mut seen_kinds = Vec::new();
        let terminal = client
            .observe("session-one", "run-1", |event| {
                seen_cursors.push(event["cursor"].as_u64().expect("cursor"));
                seen_kinds.push(event["kind"].as_str().expect("kind").to_owned());
                Ok(())
            })
            .expect("observe");
        assert_eq!(seen_cursors, vec![0, 1, 2]);
        assert_eq!(
            seen_kinds,
            vec!["run.started", "usage.updated", "run.finished"]
        );
        assert_eq!(terminal["kind"], "run.finished");
        assert_eq!(terminal["terminal"], true);
        let requests = requests.borrow();
        assert_eq!(requests[0].method, Method::Get);
        assert_eq!(
            requests[0].url,
            "http://127.0.0.1:8471/extensions/v1/sessions/session-one/runs/run-1/events"
        );
        assert_eq!(header(&requests[0], "x-nxa-grant"), Some(grant().as_str()));
        assert_eq!(
            header(&requests[0], "x-nxa-installation"),
            Some(installation().as_str())
        );
        assert_eq!(header(&requests[0], "x-nxa-operation"), None);
        assert_eq!(header(&requests[0], "authorization"), None);
        assert!(requests[0].body.is_none());

        let (mut client, _) =
            observing_client(vec![sse_response(vec![event_frame(&projected_started())])]);
        assert_eq!(
            kind(
                &client
                    .observe("session-one", "run-1", |_| Ok(()))
                    .expect_err("missing terminal")
            ),
            "protocol"
        );
    }

    #[test]
    fn observe_rejects_bad_lifecycle_and_requires_feature() {
        let mut invalid_cases: Vec<Vec<Value>> = Vec::new();
        let mut epoch = projected_started();
        epoch["epoch"] = json!(2);
        let mut epoch_finished = projected_finished(1, 1);
        epoch_finished["epoch"] = json!(2);
        invalid_cases.push(vec![epoch, epoch_finished]);
        let mut wrong_session = projected_started();
        wrong_session["session"] = json!("session-two");
        invalid_cases.push(vec![wrong_session]);
        let mut wrong_run = projected_started();
        wrong_run["run"] = json!("run-2");
        invalid_cases.push(vec![wrong_run]);
        let mut wrong_cursor = projected_started();
        wrong_cursor["cursor"] = json!(1);
        invalid_cases.push(vec![wrong_cursor]);
        let mut wrong_source = projected_started();
        wrong_source["source_sequence"] = json!(1);
        invalid_cases.push(vec![wrong_source, projected_finished(1, 1)]);
        invalid_cases.push(vec![projected_finished(0, 0)]);
        invalid_cases.push(vec![projected_usage(0, 0), projected_finished(1, 1)]);
        invalid_cases.push(vec![
            projected_started(),
            projected_usage(1, 0),
            projected_finished(2, 1),
        ]);
        let mut second_start = projected_started();
        second_start["cursor"] = json!(1);
        second_start["source_sequence"] = json!(1);
        invalid_cases.push(vec![
            projected_started(),
            second_start,
            projected_finished(2, 2),
        ]);
        invalid_cases.push(vec![
            projected_started(),
            projected_usage(1, 1),
            projected_finished(2, 1),
        ]);
        let mut nonterminal_finish = projected_finished(1, 1);
        nonterminal_finish["terminal"] = json!(false);
        invalid_cases.push(vec![projected_started(), nonterminal_finish]);
        let mut terminal_start = projected_started();
        terminal_start["terminal"] = json!(true);
        invalid_cases.push(vec![terminal_start]);
        let mut missing_detail = projected_started();
        missing_detail["detail"] = json!({});
        invalid_cases.push(vec![missing_detail]);
        let mut bad_outcome = projected_finished(1, 1);
        bad_outcome["detail"]["outcome"] = json!("unknown");
        invalid_cases.push(vec![projected_started(), bad_outcome]);
        let mut missing_counter = projected_usage(1, 1);
        missing_counter["detail"]
            .as_object_mut()
            .expect("detail")
            .remove("cache_write");
        invalid_cases.push(vec![projected_started(), missing_counter]);
        let mut negative_counter = projected_usage(1, 1);
        negative_counter["detail"]["input"] = json!(-1);
        invalid_cases.push(vec![projected_started(), negative_counter]);
        let mut bad_method = projected_usage(1, 1);
        bad_method["kind"] = json!("context.reduced");
        bad_method["detail"] = json!({
            "method": "unknown", "removed_items": 0, "retained_items": 1,
            "item_limit": 1, "retained_bytes": 1, "byte_limit": 1
        });
        invalid_cases.push(vec![projected_started(), bad_method]);
        let mut pending = projected_usage(1, 1);
        pending["kind"] = json!("approval.required");
        pending["detail"] = json!({"pending": false});
        invalid_cases.push(vec![projected_started(), pending]);

        for events in invalid_cases {
            let parts = events.iter().map(event_frame).collect();
            let (mut client, _) = observing_client(vec![sse_response(parts)]);
            let error = client
                .observe("session-one", "run-1", |_| Ok(()))
                .expect_err("invalid event");
            assert_eq!(kind(&error), "protocol");
        }

        let (mut client, _) = observing_client(vec![sse_response(vec![bytes("data: nope\n\n")])]);
        assert_eq!(
            kind(
                &client
                    .observe("session-one", "run-1", |_| Ok(()))
                    .expect_err("malformed SSE")
            ),
            "protocol"
        );

        let (mut client, _) = observing_client(vec![sse_response(vec![
            event_frame(&projected_started()),
            bytes("data: {}\n\n"),
        ])]);
        assert_eq!(
            kind(
                &client
                    .observe("session-one", "run-1", |_| Ok(()))
                    .expect_err("invalid projected event")
            ),
            "protocol"
        );

        let (mut client, _) = observing_client(vec![Ok(Response::new(200, ErrorReader))]);
        assert_eq!(
            kind(
                &client
                    .observe("session-one", "run-1", |_| Ok(()))
                    .expect_err("stream read failure")
            ),
            "interrupted"
        );

        let parts = vec![
            event_frame(&projected_started()),
            event_frame(&projected_finished(1, 1)),
        ];
        let (mut client, _) = observing_client(vec![sse_response(parts)]);
        let mut calls = 0;
        let error = client
            .observe("session-one", "run-1", |_| {
                calls += 1;
                Err(Error::Interrupted)
            })
            .expect_err("callback error");
        assert_eq!(kind(&error), "interrupted");
        assert_eq!(calls, 1);

        let mut configured = options();
        configured.capabilities = Some(json!({
            "protocol": {"min": 1, "max": 1},
            "features": ["session.create"],
            "models": ["m"],
            "read_only": true,
            "limits": {"max_sessions": 1, "max_runs": 2, "accepted_runs": 0},
            "epoch": 1
        }));
        let (transport, requests) = FakeTransport::new(vec![]);
        let mut client = HttpClient::new(transport, configured).expect("client");
        assert!(matches!(
            client.observe("session-one", "run-1", |_| Ok(())),
            Err(Error::Unsupported)
        ));
        assert!(requests.borrow().is_empty());
    }

    #[test]
    fn observe_isolates_callback_and_bounds_event_frames() {
        let parts = vec![
            event_frame(&projected_started()),
            event_frame(&projected_usage(1, 1)),
            event_frame(&projected_finished(2, 2)),
        ];
        let (mut client, _) = observing_client(vec![sse_response(parts)]);
        let mut received = Vec::new();
        let terminal = client
            .observe("session-one", "run-1", |event| {
                let mut copy = event.clone();
                received.push(copy.clone());
                copy["kind"] = json!("run.finished");
                copy["terminal"] = json!(true);
                copy["detail"]["outcome"] = json!("unknown");
                Ok(())
            })
            .expect("observe");
        assert_eq!(received.len(), 3);
        assert_eq!(terminal["kind"], "run.finished");
        assert_eq!(terminal["terminal"], true);
        assert_eq!(terminal["detail"]["outcome"], "completed");

        let events = [
            projected_started(),
            projected_usage(1, 1),
            projected_finished(2, 2),
        ];
        let event_bytes: Vec<Vec<u8>> = events
            .iter()
            .map(|event| {
                format!("data: {}", serde_json::to_string(event).expect("encode")).into_bytes()
            })
            .collect();
        let exact_max = event_bytes.iter().map(Vec::len).max().expect("frame size");
        let mut split_parts = Vec::new();
        for block in &event_bytes {
            let mut line = block.clone();
            line.push(b'\n');
            split_parts.push(line);
            split_parts.push(vec![b'\n']);
        }
        let mut configured = options();
        configured.capabilities = Some(discovery());
        configured.max_frame_bytes = Some(exact_max);
        let (transport, _) = FakeTransport::new(vec![sse_response(split_parts)]);
        let mut client = HttpClient::new(transport, configured).expect("client");
        assert_eq!(
            client
                .observe("session-one", "run-1", |_| Ok(()))
                .expect("exact max")["kind"],
            "run.finished"
        );

        let mut configured = options();
        configured.capabilities = Some(discovery());
        configured.max_frame_bytes = Some(exact_max - 1);
        let (transport, _) =
            FakeTransport::new(vec![sse_response(events.iter().map(event_frame).collect())]);
        let mut client = HttpClient::new(transport, configured).expect("client");
        assert_eq!(
            kind(
                &client
                    .observe("session-one", "run-1", |_| Ok(()))
                    .expect_err("event too large")
            ),
            "limit"
        );
    }

    #[test]
    fn closure_transport_is_injectable() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&seen);
        let transport = move |request: &Request| {
            recorded.borrow_mut().push(request.url.clone());
            Ok(Response::new(
                200,
                Cursor::new(serde_json::to_vec(&discovery()).expect("encode")),
            ))
        };
        let mut client = HttpClient::new(transport, options()).expect("client");
        assert_eq!(client.discover().expect("discover"), discovery());
        assert_eq!(
            *seen.borrow(),
            vec!["http://127.0.0.1:8471/extensions/v1/capabilities"]
        );
    }
}
