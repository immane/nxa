use super::*;

pub(super) fn discovery_cache() -> &'static Mutex<HashMap<String, CachedContextWindow>> {
    CONTEXT_DISCOVERY_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}
pub(super) fn cached_context_window(key: &str, now: Instant) -> Option<Option<u32>> {
    let cache = discovery_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache
        .get(key)
        .filter(|entry| entry.expires > now)
        .map(|entry| entry.window)
}
pub(super) fn store_context_window(key: &str, window: Option<u32>, now: Instant) {
    let ttl = if window.is_some() {
        CONTEXT_DISCOVERY_TTL
    } else {
        CONTEXT_DISCOVERY_NEGATIVE_TTL
    };
    let mut cache = discovery_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.len() >= CONTEXT_DISCOVERY_CACHE_LIMIT && !cache.contains_key(key) {
        cache.clear();
    }
    cache.insert(
        key.to_owned(),
        CachedContextWindow {
            window,
            expires: now + ttl,
        },
    );
}
/// Sends one tightly bounded metadata request using the provider's configured
/// origin. Discovery is deliberately not retried and never changes run state.
pub(super) fn read_context_metadata_response(
    provider: &OpenAiProvider,
    request: &[u8],
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let deadline = Instant::now().checked_add(Duration::from_secs(
        provider
            .operational_settings
            .context_discovery_timeout_seconds,
    ))?;
    let (status, body) = read_metadata_response(provider, request, max_bytes, deadline)?;
    (200..300).contains(&status).then_some(body)
}
pub(super) fn read_metadata_response(
    provider: &OpenAiProvider,
    request: &[u8],
    max_bytes: usize,
    deadline: Instant,
) -> Option<(u16, Vec<u8>)> {
    #[cfg(unix)]
    if provider.use_tls
        && let Some(socket) = provider.bridge_socket_path()
    {
        return bridge_transport::metadata_request(&socket, request, max_bytes, deadline);
    }
    let boundary = request.windows(4).position(|bytes| bytes == b"\r\n\r\n")? + 4;
    let (request_head, request_body) = request.split_at(boundary);
    let connect_timeout =
        Duration::from_secs(provider.operational_settings.connect_timeout_seconds);
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let mut response = Vec::new();
    if provider.use_tls {
        let mut source = spawn_tls(
            &provider.host,
            provider.port,
            request_head,
            request_body,
            &context,
            Some(deadline),
            connect_timeout,
        )
        .ok()?;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match source
                .next_chunk(
                    remaining.min(Duration::from_millis(100)),
                    Some(deadline),
                    &context,
                )
                .ok()?
            {
                Some(chunk) => {
                    response.extend_from_slice(&chunk);
                    if response.len() > max_bytes {
                        return None;
                    }
                }
                None => break,
            }
        }
    } else {
        let address = join_host_port(&provider.host, provider.port);
        let addresses =
            resolve_socket_addresses(&address, &context, Some(deadline), None).ok()??;
        let mut stream = addresses.into_iter().find_map(|address| {
            let timeout = connect_timeout_for(connect_timeout, Some(deadline), Instant::now());
            (!timeout.is_zero())
                .then(|| TcpStream::connect_timeout(&address, timeout))
                .and_then(Result::ok)
        })?;
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .ok()?;
        write_request(
            &mut stream,
            request_head,
            request_body,
            &context,
            Some(deadline),
        )
        .ok()?;
        let mut buffer = [0u8; 8192];
        while Instant::now() < deadline {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    response.extend_from_slice(&buffer[..read]);
                    if response.len() > max_bytes {
                        return None;
                    }
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::TimedOut
                        || error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => return None,
            }
        }
    }
    let boundary = response.windows(4).position(|bytes| bytes == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&response[..boundary]).ok()?;
    let status = head
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    if !(200..300).contains(&status) {
        return Some((status, Vec::new()));
    }
    let body = if head.to_ascii_lowercase().contains("chunked") {
        dechunk_bounded(&response[boundary + 4..], max_bytes)?
    } else {
        response[boundary + 4..].to_vec()
    };
    (body.len() <= max_bytes).then_some((status, body))
}
/// Distinguishes a missing model in the catalog from malformed metadata.
pub(super) fn parse_opencode_go_context_window(
    response: &[u8],
    model: &str,
) -> Option<Option<u32>> {
    let value: Value = serde_json::from_slice(response).ok()?;
    let models = value.get("opencode-go")?.get("models")?.as_object()?;
    let Some(model) = models.get(model) else {
        return Some(None);
    };
    model
        .get("limit")?
        .get("context")?
        .as_u64()
        .and_then(|tokens| u32::try_from(tokens).ok())
        .filter(|tokens| *tokens > 0)
        .map(Some)
}
/// Only a usable window is shared. A successful HTTP status can still carry
/// an error envelope, a truncated body, or invalid model metadata.
pub(super) fn ollama_discovery(response: Option<Vec<u8>>) -> ContextDiscovery {
    response
        .as_deref()
        .and_then(parse_ollama_context_window)
        .map_or(ContextDiscovery::unknown(), ContextDiscovery::found)
}
/// Reads the positive context limit exposed by Ollama's model-details API.
/// A configured `num_ctx` parameter takes precedence over architecture max.
pub(super) fn parse_ollama_context_window(response: &[u8]) -> Option<u32> {
    let value: Value = serde_json::from_slice(response).ok()?;
    if let Some(parameters) = value.get("parameters").and_then(Value::as_str) {
        for line in parameters.lines() {
            let mut fields = line.split_whitespace();
            if fields.next() == Some("num_ctx")
                && let Some(tokens) = fields.next().and_then(|value| value.parse::<u32>().ok())
                && tokens > 0
            {
                return Some(tokens);
            }
        }
    }
    value
        .get("model_info")?
        .as_object()?
        .iter()
        .find(|(key, _)| key.as_str() == "context_length" || key.ends_with(".context_length"))
        .and_then(|(_, value)| value.as_u64())
        .and_then(|tokens| u32::try_from(tokens).ok())
        .filter(|tokens| *tokens > 0)
}
