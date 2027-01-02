use super::*;

pub(super) fn candidate_error(argument_bytes: usize) -> ProviderEvent {
    if argument_bytes > nxa_core::Limits::MAX_ARG_ASSEMBLY_BYTES {
        provider_error(
            ErrorCategory::ResourceLimit,
            "tool arguments exceed 1 MiB; split the operation into smaller calls",
        )
    } else {
        provider_error(ErrorCategory::Protocol, "provider call identity is invalid")
    }
}
pub(super) fn provider_error(category: ErrorCategory, message: &'static str) -> ProviderEvent {
    ProviderEvent::Failed(
        AgentError::new(category, message, RetryGuidance::DoNotRetry)
            .expect("static safe provider message builds"),
    )
}
#[cfg(any(
    test,
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
pub(super) fn retryable_provider_error(
    category: ErrorCategory,
    message: &'static str,
) -> ProviderEvent {
    ProviderEvent::Failed(
        AgentError::new(category, message, RetryGuidance::RetryAfterBackoff)
            .expect("static safe retryable provider message builds"),
    )
}
/// Retryable failure annotated with the transport phase that failed. The phase
/// is a static token, never response data, so it stays safe for diagnostics.
pub(super) fn retryable_phase_error(
    category: ErrorCategory,
    message: &'static str,
    phase: &'static str,
) -> ProviderEvent {
    let mut correlation = CorrelationData::new();
    correlation
        .push("phase", phase)
        .expect("static transport phase is safe");
    ProviderEvent::Failed(
        AgentError::with_correlation(
            category,
            message,
            correlation,
            RetryGuidance::RetryAfterBackoff,
        )
        .expect("static safe retryable provider message builds"),
    )
}
/// Retryable connection-phase failure for an unreachable or timed-out peer.
/// A connect-stage timeout leaves the overall invocation deadline usable and
/// must use the normal backoff schedule rather than a terminal deadline error.
pub(super) fn connect_failure() -> ProviderEvent {
    retryable_phase_error(
        ErrorCategory::Protocol,
        "provider is unreachable",
        "connect",
    )
}
/// Retryable TLS handshake-stage failure for the OpenSSL helper transport.
/// The overall invocation deadline is reported separately as `Timeout`; a
/// handshake stage timeout can retry.
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
)))]
pub(super) fn tls_handshake_failure() -> ProviderEvent {
    retryable_phase_error(
        ErrorCategory::Protocol,
        "provider request failed",
        "tls_handshake",
    )
}
/// True when a connection setup stage has exhausted its own budget while the
/// overall invocation deadline is still live.
pub(super) fn stage_elapsed(stage_deadline: Option<Instant>) -> bool {
    stage_deadline.is_some_and(|at| Instant::now() >= at)
}
/// Splits a non-2xx status into its typed class and static fallback.
/// Classes stay value-free; the split exists so a rejected request body
/// (ours to fix), a billing refusal (theirs to top up), and a server
/// outage point in different directions instead of merging into one
/// undifferentiated failure.
pub(super) fn status_class(status: u16) -> (ErrorCategory, &'static str) {
    (
        match status {
            401 | 403 => ErrorCategory::Authentication,
            402 => ErrorCategory::PermissionDenied,
            400 | 413 | 422 | 431 => ErrorCategory::InvalidInput,
            429 => ErrorCategory::RateLimited,
            _ => ErrorCategory::Protocol,
        },
        match status {
            401 | 403 => "provider credentials were rejected",
            402 => "provider payment is required",
            400 | 422 => "provider request was rejected",
            413 => "provider request body is too large",
            431 => "provider request headers are too large",
            429 => "provider rate limit reached",
            _ => "provider request failed",
        },
    )
}
pub(super) fn status_retry_guidance(status: u16) -> RetryGuidance {
    // Retry only transient refusal/outage statuses that can clear without a
    // local change. Authentication, billing, routing, and request-validation
    // failures stay terminal: resending the same request cannot fix them, and
    // repeating them leaves the user waiting on an outcome that cannot change.
    // Redirects are never followed with credentials.
    if matches!(status, 408 | 425 | 429) || (500..=599).contains(&status) {
        RetryGuidance::RetryAfterBackoff
    } else {
        RetryGuidance::DoNotRetry
    }
}
/// Vendor bodies can echo prompts, paths, or credentials without any secret
/// marker. Only the status classification crosses the diagnostic boundary.
pub(super) fn status_error(status: u16) -> ProviderEvent {
    status_error_with_head(status, "")
}
pub(super) fn status_error_with_head(status: u16, head: &str) -> ProviderEvent {
    let (category, fallback) = status_class(status);
    let mut correlation = CorrelationData::new();
    correlation
        .push("http_status", status.to_string())
        .expect("numeric status is safe");
    // Support delta-seconds without adding a date parser dependency. Values
    // stay numeric and never expose untrusted header contents in diagnostics.
    if let Some(seconds) = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("retry-after")
            .then(|| value.trim().parse::<u64>().ok())
            .flatten()
    }) {
        correlation
            .push("retry_after_seconds", seconds.to_string())
            .expect("numeric retry delay is safe");
    }
    ProviderEvent::Failed(
        AgentError::with_correlation(
            category,
            fallback,
            correlation,
            status_retry_guidance(status),
        )
        .expect("static status diagnostic is safe"),
    )
}
pub(super) fn provider_error_inner(category: ErrorCategory, message: &'static str) -> AgentError {
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static safe provider message builds")
}
