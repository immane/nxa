use super::*;

/// The caller waits only until its deadline. A detached system lookup retains
/// its slot until it exits, so repeated timeouts cannot grow the thread count.
pub(super) fn resolve_socket_addresses(
    address: &str,
    context: &ProviderContext,
    deadline: Option<Instant>,
    resolve_by: Option<Instant>,
) -> Result<Option<Vec<SocketAddr>>, ProviderEvent> {
    if let Ok(address) = address.parse::<SocketAddr>() {
        return Ok(Some(vec![address]));
    }
    check_live(context, deadline)?;
    if stage_elapsed(resolve_by) {
        return Ok(None);
    }
    let slot = SetupWorkerSlot::acquire(&ACTIVE_ADDRESS_LOOKUPS, MAX_CONCURRENT_ADDRESS_LOOKUPS)
        .ok_or_else(|| {
            provider_error(
                ErrorCategory::ResourceLimit,
                "provider address lookup capacity exhausted",
            )
        })?;
    let (sender, receiver) = mpsc::channel();
    let target = address.to_owned();
    if std::thread::Builder::new()
        .name("nxa-provider-resolve".to_owned())
        .spawn(move || {
            let _slot = slot;
            let resolved = target
                .to_socket_addrs()
                .ok()
                .map(|addresses| addresses.collect::<Vec<_>>());
            let _ = sender.send(resolved);
        })
        .is_err()
    {
        // Never fall back to an unbounded lookup on the caller thread.
        return Err(provider_error(
            ErrorCategory::Protocol,
            "provider address resolution failed",
        ));
    }
    let wait_deadline = resolve_by.map_or(deadline, |at| {
        deadline.map_or(Some(at), |end| Some(end.min(at)))
    });
    loop {
        check_live(context, deadline)?;
        if stage_elapsed(resolve_by) {
            return Ok(None);
        }
        match receiver.recv_timeout(quantum_for(wait_deadline).min(Duration::from_millis(50))) {
            Ok(resolved) => {
                check_live(context, deadline)?;
                if stage_elapsed(resolve_by) {
                    return Ok(None);
                }
                return Ok(resolved);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}
/// Opens a plain-HTTP connection with a bounded connect timeout. `deadline` is
/// the overall invocation deadline. `connect_by` optionally caps the whole
/// connection stage across address attempts while leaving overall deadline
/// expiry classified as `Timeout`.
pub(super) fn connect_plain(
    host: &str,
    port: u16,
    context: &ProviderContext,
    deadline: Option<Instant>,
    connect_by: Option<Instant>,
    connect_timeout: Duration,
) -> Result<TcpStream, ProviderEvent> {
    check_live(context, deadline)?;
    if stage_elapsed(connect_by) {
        return Err(connect_failure());
    }
    let address = join_host_port(host, port);
    let addresses = match resolve_socket_addresses(&address, context, deadline, connect_by) {
        Ok(Some(addresses)) => addresses,
        Ok(None) => {
            check_live(context, deadline)?;
            return Err(connect_failure());
        }
        Err(failure) => return Err(failure),
    };
    let connect_budget = connect_by.map_or(deadline, |at| {
        deadline.map_or(Some(at), |end| Some(end.min(at)))
    });
    for address in addresses {
        check_live(context, deadline)?;
        if stage_elapsed(connect_by) {
            return Err(connect_failure());
        }
        let timeout = connect_timeout_for(connect_timeout, connect_budget, Instant::now());
        match TcpStream::connect_timeout(&address, timeout.max(Duration::from_millis(1))) {
            Ok(stream) => {
                check_live(context, deadline)?;
                if stage_elapsed(connect_by) {
                    return Err(connect_failure());
                }
                return Ok(stream);
            }
            Err(error) if retryable_connection_error(&error) => {}
            Err(_) => {
                check_live(context, deadline)?;
                return Err(provider_error(
                    ErrorCategory::Protocol,
                    "provider socket creation failed locally",
                ));
            }
        }
    }
    check_live(context, deadline)?;
    Err(connect_failure())
}
pub(super) fn write_request(
    stream: &mut TcpStream,
    head: &[u8],
    body: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
) -> Result<(), ProviderEvent> {
    for mut bytes in [head, body] {
        while !bytes.is_empty() {
            check_live(context, deadline)?;
            stream
                .set_write_timeout(Some(quantum_for(deadline).max(Duration::from_millis(1))))
                .map_err(|_| {
                    provider_error(
                        ErrorCategory::Protocol,
                        "provider socket configuration failed",
                    )
                })?;
            match stream.write(bytes) {
                Ok(0) => {
                    return Err(retryable_phase_error(
                        ErrorCategory::Protocol,
                        "provider request failed",
                        "request_write",
                    ));
                }
                Ok(written) => bytes = &bytes[written..],
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::Interrupted
                            | std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => {
                    return Err(retryable_phase_error(
                        ErrorCategory::Protocol,
                        "provider request failed",
                        "request_write",
                    ));
                }
            }
        }
    }
    check_live(context, deadline)
}
/// Spawns the verified-TLS helper, writes one request into its encrypted
/// pipe, and returns the stdout pump source. The bearer credential travels
/// inside the pipe (argv carries only host and port, never the secret).
/// Dropping the source terminates the helper.
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
pub(super) fn spawn_tls(
    host: &str,
    port: u16,
    head: &[u8],
    body: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
    connect_timeout: Duration,
) -> Result<TlsSource, ProviderEvent> {
    check_live(context, deadline)?;
    let target = join_host_port(host, port);
    let executable = std::env::var_os("NXA_OPENSSL_EXECUTABLE")
        .filter(|path| std::path::Path::new(path).is_absolute())
        .unwrap_or_else(|| "openssl".into());
    let mut command = std::process::Command::new(executable);
    command
        .arg("s_client")
        .arg("-connect")
        .arg(&target)
        .arg("-quiet")
        .arg("-verify_return_error");
    if is_ip_literal(host) {
        command.arg("-verify_ip").arg(host);
    } else {
        command
            .arg("-verify_hostname")
            .arg(host)
            .arg("-servername")
            .arg(host);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    check_live(context, deadline)?;
    let mut child: Child = command
        .spawn()
        .map_err(|_| provider_error(ErrorCategory::Protocol, "TLS helper is unavailable"))?;
    let request: Vec<u8> = head.iter().chain(body.iter()).copied().collect();
    let stderr = child.stderr.take().ok_or_else(|| {
        kill_child(&mut child);
        provider_error(ErrorCategory::Protocol, "TLS helper pipe is unavailable")
    })?;
    let (security_sender, security_receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = security_sender.send(tls_terminal_diagnostic(stderr));
    });
    let Some(mut stdin) = child.stdin.take() else {
        kill_child(&mut child);
        return Err(provider_error(
            ErrorCategory::Protocol,
            "TLS helper pipe is unavailable",
        ));
    };
    {
        // `-quiet` implies `-ign_eof`: dropping stdin after the request
        // does not close the connection from our side.
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = sender.send(stdin.write_all(&request));
        });
        loop {
            if let Err(failure) = check_live(context, deadline) {
                kill_child(&mut child);
                return Err(failure);
            }
            match receiver.recv_timeout(quantum_for(deadline).max(Duration::from_millis(1))) {
                Ok(Ok(())) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => {
                    kill_child(&mut child);
                    let security = security_receiver
                        .recv_timeout(quantum_for(deadline).max(Duration::from_millis(1)))
                        .unwrap_or(true);
                    check_live(context, deadline)?;
                    return Err(if security {
                        provider_error(ErrorCategory::Protocol, "TLS verification failed")
                    } else {
                        tls_handshake_failure()
                    });
                }
            }
        }
    }
    drop(child.stdin.take());
    let stdout = child.stdout.take();
    let Some(stdout) = stdout else {
        kill_child(&mut child);
        return Err(provider_error(
            ErrorCategory::Protocol,
            "provider response failed",
        ));
    };
    let (sender, receiver) = mpsc::sync_channel::<Result<Vec<u8>, std::io::Error>>(TLS_PUMP_CHUNKS);
    std::thread::spawn(move || {
        let mut reader = stdout;
        loop {
            let mut chunk = [0u8; TLS_PUMP_CHUNK_BYTES];
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    if sender.send(Ok(chunk[..read].to_vec())).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = sender.send(Err(error));
                    break;
                }
            }
        }
    });
    Ok(TlsSource {
        receiver,
        child,
        started: Instant::now(),
        first_byte: true,
        connect_timeout,
        security_receiver,
    })
}
#[cfg(any(
    test,
    not(any(
        target_os = "macos",
        all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
    ))
))]
pub(super) fn tls_terminal_diagnostic(mut reader: impl Read) -> bool {
    // Drain without retaining/logging diagnostics. Only a terminal-failure bit
    // crosses this boundary, with bounded rolling storage across reads.
    let mut tail = String::new();
    let mut terminal = false;
    let mut bytes = [0u8; 1024];
    loop {
        match reader.read(&mut bytes) {
            Ok(0) => return terminal,
            Ok(read) => {
                tail.push_str(&String::from_utf8_lossy(&bytes[..read]).to_ascii_lowercase());
                terminal |= [
                    "verify error",
                    "verification error",
                    "certificate verify failed",
                    "hostname mismatch",
                    "ip address mismatch",
                    "no protocols available",
                    "no shared cipher",
                    "unknown option",
                    "unrecognized option",
                    "invalid command",
                    "error setting certificate",
                    "error setting verify",
                    "unable to load",
                ]
                .iter()
                .any(|marker| tail.contains(marker));
                tail = tail
                    .chars()
                    .rev()
                    .take(128)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return true,
        }
    }
}
/// Terminates a TLS helper without blocking the worker.
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
pub(super) fn kill_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}
/// True for IP literals, which need `-verify_ip` instead of
/// `-verify_hostname` on the `s_client` command line.
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
pub(super) fn is_ip_literal(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}
/// Joins a validated host with a port for dialing and the `host` header,
/// bracketing IPv6 literals (`::1` becomes `[::1]:port`).
pub(super) fn join_host_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}
/// Logs only static provider diagnostics, retry classification, and numeric
/// metadata. Request/response bodies, prompts, and credentials never enter this
/// diagnostic line.
pub(super) fn log_provider_failure(
    error: &AgentError,
    attempt: usize,
    max_attempts: u32,
    delay: Option<Duration>,
    elapsed: Duration,
) {
    let correlation = |name: &str| {
        error
            .correlation()
            .iter()
            .find(|(key, _)| key == name)
            .map_or("none", |(_, value)| value.as_str())
    };
    let http_status = correlation("http_status");
    let phase = correlation("phase");
    let tool_index = correlation("tool_index");
    let retry = delay.map_or_else(
        || "not-scheduled".to_owned(),
        |delay| format!("in {delay:?}"),
    );
    diagnostic(format_args!(
        "nxa-openai: provider attempt {attempt}/{max_attempts} failed: category={:?}, retry={:?} ({retry}), http_status={http_status}, phase={phase}, tool_index={tool_index}, elapsed_ms={}, message={}",
        error.category(),
        error.retry(),
        elapsed.as_millis(),
        error.message(),
    ));
}
pub(super) fn diagnostic(message: std::fmt::Arguments<'_>) {
    let stderr = std::io::stderr();
    diagnostic_to(message, &mut stderr.lock(), stderr.is_terminal());
}
// The full-screen frontend owns terminal output. Only redirected stderr may
// receive provider diagnostics; run-scoped discovery metadata uses its logger.
pub(super) fn diagnostic_to(
    message: std::fmt::Arguments<'_>,
    writer: &mut impl Write,
    terminal: bool,
) {
    if !terminal {
        let _ = writeln!(writer, "{message}");
    }
}
