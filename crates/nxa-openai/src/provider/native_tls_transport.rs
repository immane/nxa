//! Native HTTPS on macOS and Windows. The platform verifies the peer and
//! configured hostname before any provider request is sent.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use native_tls::{HandshakeError, Protocol, TlsConnector, TlsStream};
use nxa_core::{ErrorCategory, ProviderContext, ProviderEvent};

use super::{
    ChunkSource, SetupWorkerSlot, check_live, connect_failure, connect_plain, provider_error,
    retryable_phase_error, retryable_provider_error, stage_elapsed,
};

const TLS_POLL: Duration = Duration::from_millis(20);
const MAX_CONCURRENT_HANDSHAKES: usize = 16;
static ACTIVE_HANDSHAKES: Mutex<usize> = Mutex::new(0);

pub(super) fn spawn_tls(
    host: &str,
    port: u16,
    head: &[u8],
    body: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
    connect_timeout: Duration,
) -> Result<NativeTlsSource, ProviderEvent> {
    check_live(context, deadline)?;
    let connect_by = Instant::now() + connect_timeout;
    let connect_by = deadline.map_or(connect_by, |end| end.min(connect_by));
    let socket = connect_plain(
        host,
        port,
        context,
        deadline,
        Some(connect_by),
        connect_timeout,
    )?;
    let socket_config_error = |_| {
        provider_error(
            ErrorCategory::Protocol,
            "provider socket configuration failed",
        )
    };
    socket.set_nonblocking(true).map_err(socket_config_error)?;
    let shutdown_socket = socket.try_clone().map_err(socket_config_error)?;
    let host = host.to_owned();
    let worker_context = context.clone();
    let result = wait_for_handshake(context, deadline, connect_by, move || {
        handshake(&host, socket, &worker_context, deadline, connect_by)
    });
    if result.is_err() {
        // Interrupt socket I/O even if the native call has not returned yet.
        let _ = shutdown_socket.shutdown(Shutdown::Both);
    }
    let mut stream = result?;
    send_verified(&mut stream, head, body, context, deadline)?;
    Ok(NativeTlsSource { stream })
}

/// Native TLS initialization or trust evaluation can block on a nonblocking socket.
/// A worker that outlives the caller's deadline keeps its slot until it exits.
fn wait_for_handshake<T: Send + 'static>(
    context: &ProviderContext,
    deadline: Option<Instant>,
    connect_by: Instant,
    handshake: impl FnOnce() -> Result<T, ProviderEvent> + Send + 'static,
) -> Result<T, ProviderEvent> {
    handshake_stage_live(context, deadline, connect_by)?;
    let slot = SetupWorkerSlot::acquire(&ACTIVE_HANDSHAKES, MAX_CONCURRENT_HANDSHAKES).ok_or_else(
        || {
            provider_error(
                ErrorCategory::ResourceLimit,
                "provider TLS handshake capacity exhausted",
            )
        },
    )?;
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("nxa-provider-tls".to_owned())
        .spawn(move || {
            let result = handshake();
            drop(slot);
            let _ = sender.send(result);
        })
        .map_err(|_| {
            provider_error(
                ErrorCategory::Protocol,
                "provider TLS worker is unavailable",
            )
        })?;

    loop {
        check_live(context, deadline)?;
        let remaining = connect_by.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining.min(TLS_POLL)) {
            Ok(result) => {
                check_live(context, deadline)?;
                let stream = result?;
                handshake_stage_live(context, deadline, connect_by)?;
                return Ok(stream);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                handshake_stage_live(context, deadline, connect_by)?
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                handshake_stage_live(context, deadline, connect_by)?;
                return Err(provider_error(
                    ErrorCategory::Protocol,
                    "provider TLS worker failed",
                ));
            }
        }
    }
}

fn handshake(
    host: &str,
    socket: TcpStream,
    context: &ProviderContext,
    deadline: Option<Instant>,
    connect_by: Instant,
) -> Result<TlsStream<TcpStream>, ProviderEvent> {
    handshake_stage_live(context, deadline, connect_by)?;
    let connector = TlsConnector::builder()
        .min_protocol_version(Some(Protocol::Tlsv12))
        .build()
        .map_err(|_| provider_error(ErrorCategory::Protocol, "native TLS is unavailable"))?;
    handshake_stage_live(context, deadline, connect_by)?;
    let mut handshake = connector.connect(host, socket);
    while let Err(HandshakeError::WouldBlock(pending)) = handshake {
        handshake_stage_live(context, deadline, connect_by)?;
        wait(Some(connect_by));
        handshake_stage_live(context, deadline, connect_by)?;
        handshake = pending.handshake();
    }
    finish_handshake(handshake, context, deadline, connect_by)
}

fn finish_handshake<T, E>(
    handshake: Result<T, E>,
    context: &ProviderContext,
    deadline: Option<Instant>,
    connect_by: Instant,
) -> Result<T, ProviderEvent> {
    check_live(context, deadline)?;
    // A definitive failure stays terminal even if the handshake used its entire stage budget.
    let stream = handshake.map_err(|_| {
        provider_error(
            ErrorCategory::Protocol,
            "provider TLS handshake or certificate verification failed",
        )
    })?;
    handshake_stage_live(context, deadline, connect_by)?;
    Ok(stream)
}

fn handshake_stage_live(
    context: &ProviderContext,
    deadline: Option<Instant>,
    connect_by: Instant,
) -> Result<(), ProviderEvent> {
    check_live(context, deadline)?;
    if stage_elapsed(Some(connect_by)) {
        return Err(connect_failure());
    }
    Ok(())
}

fn send_verified(
    stream: &mut impl Write,
    head: &[u8],
    body: &[u8],
    context: &ProviderContext,
    deadline: Option<Instant>,
) -> Result<(), ProviderEvent> {
    let failed = || retryable_provider_error(ErrorCategory::Protocol, "provider request failed");
    for mut part in [head, body] {
        while !part.is_empty() {
            check_live(context, deadline)?;
            match stream.write(part) {
                Ok(0) => return Err(failed()),
                Ok(written) => part = &part[written..],
                Err(error) if error.kind() == ErrorKind::WouldBlock => wait(deadline),
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err(failed()),
            }
        }
    }
    loop {
        check_live(context, deadline)?;
        match stream.flush() {
            Ok(()) => return check_live(context, deadline),
            Err(error) if error.kind() == ErrorKind::WouldBlock => wait(deadline),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(failed()),
        }
    }
}

fn wait(deadline: Option<Instant>) {
    std::thread::sleep(
        deadline
            .map(|end| end.saturating_duration_since(Instant::now()))
            .unwrap_or(TLS_POLL)
            .min(TLS_POLL),
    );
}

pub(super) struct NativeTlsSource {
    stream: TlsStream<TcpStream>,
}

impl ChunkSource for NativeTlsSource {
    fn next_chunk(
        &mut self,
        quantum: Duration,
        deadline: Option<Instant>,
        context: &ProviderContext,
    ) -> Result<Option<Vec<u8>>, ProviderEvent> {
        check_live(context, deadline)?;
        let mut bytes = [0; 8192];
        match self.stream.read(&mut bytes) {
            Ok(0) => Ok(None),
            Ok(read) => Ok(Some(bytes[..read].to_vec())),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                let poll = Instant::now() + quantum.min(TLS_POLL);
                wait(Some(deadline.map_or(poll, |end| poll.min(end))));
                check_live(context, deadline)?;
                Ok(Some(Vec::new()))
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => Ok(Some(Vec::new())),
            Err(_) => Err(retryable_phase_error(
                ErrorCategory::Protocol,
                "provider response failed",
                "tls_read",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use nxa_core::RetryGuidance;

    use super::*;

    #[test]
    fn partial_writes_keep_the_request_bytes_exact() {
        struct Partial {
            bytes: Vec<u8>,
            blocked: bool,
        }
        impl Write for Partial {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.bytes.len() >= 16384 && !self.blocked {
                    self.blocked = true;
                    return Err(ErrorKind::WouldBlock.into());
                }
                let count = bytes.len().min(4093);
                self.bytes.extend_from_slice(&bytes[..count]);
                Ok(count)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let context = ProviderContext::new(Duration::ZERO, false, None);
        let mut stream = Partial {
            bytes: Vec::new(),
            blocked: false,
        };
        let body = "工具结果\n".repeat(8192);
        send_verified(&mut stream, b"head", body.as_bytes(), &context, None).unwrap();
        assert!(stream.blocked);
        assert_eq!(stream.bytes, [b"head".as_slice(), body.as_bytes()].concat());
    }

    #[test]
    fn stalled_peer_does_not_receive_credentials_or_hold_the_handshake_open() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            // Let the client time out first; closing here would cause a handshake failure.
            socket
                .set_read_timeout(Some(Duration::from_secs(65)))
                .unwrap();
            let mut bytes = Vec::new();
            if let Err(error) = socket.read_to_end(&mut bytes) {
                assert!(matches!(
                    error.kind(),
                    ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::ConnectionReset
                ));
            }
            bytes
        });
        let marker = b"Authorization: Bearer synthetic-private-fixture";
        let context = ProviderContext::new(Duration::ZERO, false, None);
        let result = spawn_tls(
            "127.0.0.1",
            port,
            marker,
            b"",
            &context,
            Some(Instant::now() + Duration::from_secs(60)),
            Duration::from_millis(250),
        );
        let Err(ProviderEvent::Failed(error)) = result else {
            panic!("a stalled TLS handshake must fail");
        };
        assert_eq!(error.category(), ErrorCategory::Protocol, "{error:?}");
        assert_eq!(error.retry(), RetryGuidance::RetryAfterBackoff, "{error:?}");
        assert_eq!(error.message(), "provider is unreachable");
        assert!(
            error
                .correlation()
                .iter()
                .any(|(key, value)| { key == "phase" && value == "connect" })
        );
        assert!(
            !peer
                .join()
                .unwrap()
                .windows(marker.len())
                .any(|window| window == marker)
        );
    }

    #[test]
    fn definitive_handshake_failure_takes_priority_over_stage_expiry() {
        let context = ProviderContext::new(Duration::ZERO, false, None);
        let now = Instant::now();
        let result = finish_handshake(
            Err::<(), _>(()),
            &context,
            Some(now + Duration::from_secs(5)),
            now,
        );
        assert!(matches!(
            result,
            Err(ProviderEvent::Failed(error))
                if error.category() == ErrorCategory::Protocol
                    && error.retry() == RetryGuidance::DoNotRetry
                    && error.message() == "provider TLS handshake or certificate verification failed"
        ));

        let result = finish_handshake(Err::<(), _>(()), &context, Some(now), now);
        assert!(matches!(
            result,
            Err(ProviderEvent::Failed(error)) if error.category() == ErrorCategory::Timeout
        ));
    }

    #[test]
    fn connection_deadline_returns_while_the_native_worker_is_blocked() {
        let context = ProviderContext::new(Duration::ZERO, false, None);
        let now = Instant::now();
        let (release, blocked) = mpsc::channel::<()>();
        let result = wait_for_handshake(
            &context,
            Some(now + Duration::from_secs(10)),
            now + Duration::from_millis(250),
            move || {
                let _ = blocked.recv_timeout(Duration::from_secs(5));
                Ok(())
            },
        );
        release
            .send(())
            .expect("worker still waiting when caller returns");
        assert!(matches!(
            result,
            Err(ProviderEvent::Failed(error))
                if error.category() == ErrorCategory::Protocol
                    && error.retry() == RetryGuidance::RetryAfterBackoff
        ));
    }

    #[test]
    fn handshake_stage_timeout_is_retryable_until_the_overall_deadline_expires() {
        let context = ProviderContext::new(Duration::ZERO, false, None);
        let now = Instant::now();
        let stage = handshake_stage_live(&context, Some(now + Duration::from_secs(5)), now)
            .expect_err("an expired handshake stage fails");
        assert!(matches!(
            &stage,
            ProviderEvent::Failed(error)
                if error.category() == ErrorCategory::Protocol
                    && error.message() == "provider is unreachable"
                    && error.retry() == RetryGuidance::RetryAfterBackoff
                    && error.correlation().iter().any(|(key, value)| {
                        key == "phase" && value == "connect"
                    })
        ));
        let overall = handshake_stage_live(&context, Some(now - Duration::from_millis(1)), now)
            .expect_err("an expired overall deadline stays terminal");
        assert!(matches!(
            overall,
            ProviderEvent::Failed(error)
                if error.category() == ErrorCategory::Timeout
                    && error.retry() == RetryGuidance::DoNotRetry
        ));
    }
}
