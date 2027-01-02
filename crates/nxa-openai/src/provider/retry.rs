use super::*;

pub(super) fn retry_exchange(
    settings: &ProviderSettings,
    context: &ProviderContext,
    deadline: Option<Instant>,
    sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    mut exchange: impl FnMut(&(dyn Fn(ProviderEvent) + Send + Sync)) -> Vec<ProviderEvent>,
    mut wait: impl FnMut(&ProviderContext, Option<Instant>, Duration) -> Result<(), ProviderEvent>,
) -> Vec<ProviderEvent> {
    // Keep this guard here as well as at the public entry point: no caller of
    // the retry driver can accidentally create an unbounded deadline-free loop.
    let deadline = Some(call_deadline(deadline, settings, Instant::now()));
    let max_attempts = if context.single_attempt() {
        1
    } else {
        u32::try_from(settings.retry_backoff_seconds.len().saturating_add(1)).unwrap_or(u32::MAX)
    };
    let mut retry = 0usize;
    loop {
        let attempt_started = Instant::now();
        if let Err(failure) = check_live(context, deadline) {
            return vec![failure];
        }
        let emitted = AtomicBool::new(false);
        let tracked_sink = |event| {
            emitted.store(true, Ordering::Relaxed);
            sink(event);
        };
        let mut events = exchange(&tracked_sink);
        let attempt_elapsed = attempt_started.elapsed();
        if let Err(failure) = check_live(context, deadline) {
            return vec![failure];
        }
        let retryable = !emitted.load(Ordering::Relaxed) && has_retryable_terminal(&events);
        let mut delay = if context.single_attempt() {
            None
        } else {
            retry_delay(settings, retry)
        };
        if let Some(ProviderEvent::Failed(error)) = events.last()
            && let (Some(current), Some(seconds)) = (
                delay,
                error
                    .correlation()
                    .iter()
                    .find(|(key, _)| key == "retry_after_seconds")
                    .and_then(|(_, value)| value.parse::<u64>().ok()),
            )
        {
            // A server-directed wait is always a minimum.
            delay = Some(current.max(Duration::from_secs(seconds)));
        }
        // Do not promise a retry that cannot start before the call deadline.
        // Returning the original failure (for example a rate limit with a
        // long Retry-After) is more accurate than replacing it with a timeout.
        let scheduled = delay.filter(|delay| retryable && retry_fits(deadline, *delay));
        if let Some(ProviderEvent::Failed(error)) = events.last() {
            log_provider_failure(
                error,
                retry.saturating_add(1),
                max_attempts,
                scheduled,
                attempt_elapsed,
            );
        }
        let Some(delay) = scheduled else {
            if retryable
                && delay.is_some()
                && let Some(ProviderEvent::Failed(error)) = events.last_mut()
            {
                // A new runtime invocation must not bypass this deadline
                // decision, especially a server-directed minimum wait.
                *error = AgentError::with_correlation(
                    error.category(),
                    error.message(),
                    error.correlation().clone(),
                    RetryGuidance::DoNotRetry,
                )
                .expect("existing provider error is valid");
            }
            return events;
        };
        // This notice bypasses `tracked_sink`: it is retry progress, not
        // provisional output, and must not suppress replay of the failed
        // attempt. It is emitted only when no provisional event escaped.
        let category = match events.last() {
            Some(ProviderEvent::Failed(error)) => error.category(),
            _ => ErrorCategory::Protocol,
        };
        sink(ProviderEvent::Retrying {
            attempt: u32::try_from(retry).unwrap_or(u32::MAX).saturating_add(1),
            max_attempts,
            delay_seconds: delay.as_secs(),
            category,
        });
        if let Err(failure) = wait(context, deadline, delay) {
            return vec![failure];
        }
        retry = retry.saturating_add(1);
    }
}
pub(super) fn has_retryable_terminal(events: &[ProviderEvent]) -> bool {
    matches!(
        events.last(),
        Some(ProviderEvent::Failed(error))
            if error.retry() == RetryGuidance::RetryAfterBackoff
    )
}
pub(super) fn call_deadline(
    deadline: Option<Instant>,
    settings: &ProviderSettings,
    now: Instant,
) -> Instant {
    // A caller-supplied run deadline may be much farther out than one call
    // should ever take (the server default is 24 hours). Cap every invocation,
    // including its retries, at the configured call timeout so a stalled or
    // half-open response cannot hold the run open indefinitely.
    let cap = now + Duration::from_secs(settings.fallback_call_timeout_seconds);
    deadline.map_or(cap, |at| at.min(cap))
}
pub(super) fn retry_delay(settings: &ProviderSettings, retry: usize) -> Option<Duration> {
    settings
        .retry_backoff_seconds
        .get(retry)
        .map(|seconds| Duration::from_secs(*seconds))
}
/// True when the wait leaves time for another attempt before the deadline.
pub(super) fn retry_fits(deadline: Option<Instant>, delay: Duration) -> bool {
    deadline.is_none_or(|at| {
        Instant::now()
            .checked_add(delay)
            .is_some_and(|retry_at| retry_at < at)
    })
}
pub(super) fn connect_timeout_for(
    timeout: Duration,
    deadline: Option<Instant>,
    now: Instant,
) -> Duration {
    deadline.map_or(timeout, |at| timeout.min(at.saturating_duration_since(now)))
}
pub(super) fn wait_before_retry(
    context: &ProviderContext,
    deadline: Option<Instant>,
    delay: Duration,
) -> Result<(), ProviderEvent> {
    let started = Instant::now();
    loop {
        check_live(context, deadline)?;
        let remaining = delay.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(
            remaining
                .min(Duration::from_millis(50))
                .min(quantum_for(deadline)),
        );
    }
}
pub(super) fn retryable_connection_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::AddrNotAvailable
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::HostUnreachable
            | std::io::ErrorKind::NetworkUnreachable
            | std::io::ErrorKind::NetworkDown
    )
}
