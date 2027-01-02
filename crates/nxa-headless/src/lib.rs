#![forbid(unsafe_code)]

//! Headless transports and test fixtures.
//!
//! [`stdio`] is the production interactive mode; [`one_shot`] is the explicit
//! production single-task command. This file implements the legacy test runner.
//!
//! With the `testing` feature the standalone fixture runner builds the
//! runtime with a scripted `FakeProvider` plus `FakeTool` set, submits one task taken from
//! argv, drains both event channels to the terminal [`RunOutcome`], and
//! exits. No approval handler is configured, so confirmation-required calls
//! exercise the denial path (denied, never executed, never hung).
//!
//! Output contract (unstable test-only revision `m0-test-1`, see
//! [`OUTPUT_REV`]): stdout carries ONLY machine-readable event/result lines,
//! one record per line, each starting with `rev=m0-test-1 `. Fields are
//! space-separated `key=value` pairs. Every value is percent-encoded over
//! its UTF-8 bytes (see [`sanitize`]): bytes outside the RFC 3986
//! unreserved set `A-Za-z0-9-._~` become `%XX` with uppercase hex, so no
//! raw space, `=`, newline, or ESC byte can appear inside a value and every
//! `%` starts a complete escape. Decode a record by splitting it on spaces,
//! splitting each field at its first `=`, and calling [`percent_decode`] on
//! the value. Encoding is reversible for any UTF-8 text; malformed escapes
//! and non-UTF-8 byte sequences are rejected by the decoder. No `Debug`
//! formatting is used. Event lines are sorted by per-run sequence before
//! printing. Diagnostics and `FAKE_BANNER` go to stderr only.
//!
//! Report retention separates mandatory control records (`RunStarted`, model
//! request lifecycle, committed context reductions, approvals, tool lifecycle,
//! usage, terminal) from presentation data (text, previews, progress). Mandatory records are never dropped because
//! presentation filled the budget: presentation lines are bounded by
//! [`MAX_REPORT_EVENTS`] and the exact encoded bytes left under
//! [`MAX_REPORT_BYTES`], and the oldest presentation lines are evicted first
//! when mandatory lines need the space. If mandatory records exceed their own
//! finite reserve ([`MAX_MANDATORY_EVENTS`]/[`MAX_MANDATORY_BYTES`]), the
//! report is refused with an explicit operation error instead of dropping a
//! mandatory record. Every line is formatted on receipt and memory is exactly
//! the sum of the retained encoded lines, including approval args previews
//! and error correlation diagnostics. Dropped presentation sets
//! [`HeadlessReport::truncated`], as does upstream runtime content truncation. Counters
//! describe observed events only. A finalized snapshot is required to establish
//! upstream completeness; an unavailable or invalid snapshot refuses the report.
//!
//! Lifecycle bounds: the consume watchdog is the runtime's remaining
//! run-duration budget plus [`WATCHDOG_SLACK`]. If it expires, the library
//! requests runtime cancellation before dropping the driver and reconciles
//! within [`RECONCILE_TIMEOUT`], so an error path never skips the requested
//! cancellation or waits forever. Runtime teardown waits at most
//! [`SHUTDOWN_TIMEOUT`] for blocking workers; that only stops waiting, it
//! does not kill work, and the runtime owner quarantines workers that
//! outlive the wait.
//!
//! Task routing (test-only stand-in, not a product default): the task string
//! is submitted verbatim as the run input; the fake script is picked by
//! prefix: `deny: ...` proposes a `host_write` call (denial path), `refuse:
//! ...` refuses, anything else answers with a `host_read` call plus text
//! (completed path).
//!
//! Exit-code mapping: 0 = completed with no denied calls; 3 = completed run
//! containing denied calls (headless denial); 1 = failed or refused run, or
//! an operational entry-point failure (runtime setup, rejected submit,
//! watchdog expiry, closed channel); 4 = cancelled; 5 = limit reached;
//! 2 = usage error (missing, empty, oversize, or non-UTF-8 argv input);
//! 6 = the stdout consumer closed early (broken pipe), so the process
//! stopped writing deliberately instead of panicking. A denied tool call
//! surfaces as `Completed` at run level with a `Denied`/`NotStarted` tool
//! outcome, hence the distinct code 3.
//!
//! # Interactive stdio mode
//!
//! `nxa-headless --stdio [...]` is a separate, long-lived mode over the
//! revision-1 private pipe protocol in `docs/contracts/06-stdio-protocol.md`.
//! It loads production configuration with the TUI settings profile, waits
//! for a `hello`, negotiates revision 1, and then serves up to eight
//! sessions on stdin/stdout. stdout carries only newline-delimited JSON
//! frames; stderr carries redacted diagnostics. The one-shot mode above is
//! unchanged and never touches this module.

pub mod cli;
pub mod one_shot;
#[cfg(unix)]
mod peer;
pub mod stdio;
pub use nxa_openai::preset_models;

#[cfg(any(test, feature = "testing"))]
mod retention;

mod observation;
#[cfg(any(test, feature = "testing"))]
use observation::script_for;

mod credentials;
use credentials::*;
mod encoding;
use encoding::*;
pub use encoding::{percent_decode, write_report_lines};
mod watchdog;
use watchdog::*;
mod completion;
use completion::*;

#[cfg(any(test, feature = "testing"))]
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::io::Write;
#[cfg(any(test, feature = "testing"))]
use std::sync::Arc;
use std::time::Duration;
#[cfg(any(test, feature = "testing"))]
use std::time::Instant;

#[cfg(any(test, feature = "testing"))]
use nxa_core::commands::EventSequence;
use nxa_core::{
    CancelCommand, CommandReply, GetSnapshotCommand, RequestId, RunId, RunLifecycle, RunOutcome,
};
#[cfg(any(test, feature = "testing"))]
use nxa_core::{
    CorrelationData, EventPayload, Limits, RunEvent, RunFinished, SessionId, SubmitCommand,
    ToolRegistration,
};
#[cfg(any(test, feature = "testing"))]
use nxa_fakes::{FakeProvider, FakeTool, candidate, stop_turn, tool_turn};
use nxa_runtime::Runtime;
#[cfg(any(test, feature = "testing"))]
use nxa_runtime::transport::{ORDERED_EVENT_BUFFER_CAPACITY, OrderedEventConsumer};
#[cfg(any(test, feature = "testing"))]
use nxa_runtime::{EventStreams, Policy, RuntimeConfig};

/// Unstable test-only output revision. Parsers must exact-match this.
pub const OUTPUT_REV: &str = "m0-test-1";

/// Self-identifying banner, printed to stderr (never stdout). A missing real
/// configuration must never look like a real successful task.
#[cfg(any(test, feature = "testing"))]
pub const FAKE_BANNER: &str = "nxa-headless: FAKE TEST-ONLY wiring rev m0-test-1 (scripted FakeProvider + FakeTool, ephemeral, NO approval handler; confirmation-required calls are denied). This is never a real task run.";

/// Usage hint for stderr diagnostics.
#[cfg(any(test, feature = "testing"))]
pub const USAGE: &str = "usage: nxa-headless [--mode plan|build|<custom>] <task>; prefix with 'deny:' to exercise headless denial, 'refuse:' for refusal; interactive: nxa-headless --stdio [--config FILE] [--base-config FILE] [--config-overlay FILE]... [--tools-root DIR] [--strict-tools] [--permission-mode strict|development|unrestricted] [--network enabled|disabled] [--history DIR|--history-default] [--scripted-provider]";

/// Exit code for a stdout consumer that closed early (broken pipe). The
/// report is incomplete by construction, so this is deliberately distinct
/// from both success and the usage/operation error codes.
pub const EXIT_STDOUT_CLOSED: i32 = 6;

/// Extra wait beyond the runtime's own remaining run-duration budget before
/// the consume watchdog gives up. The runtime enforces its deadline; the
/// slack only covers scheduling and shutdown, so the watchdog can never
/// truncate a run the runtime still considers live.
pub const WATCHDOG_SLACK: Duration = Duration::from_secs(5);

/// Bounded post-cancel reconciliation window. After a watchdog expiry or a
/// closed control channel, the headless driver requests runtime cancellation
/// and waits at most this long (for the cancel request and again for the
/// terminal record) before reporting the error. The error path never skips
/// the requested cancellation and never waits indefinitely.
pub const RECONCILE_TIMEOUT: Duration = Duration::from_secs(1);

/// Finite wait for blocking workers during runtime teardown. Stopping the
/// wait does not cancel or kill the worker; it only stops waiting. Workers
/// that outlive the wait are quarantined by the runtime owner, and process
/// exit must not block on arbitrary blocking code.
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

/// M0-TEST: maximum presentation records retained for one
/// [`HeadlessReport`]. Extra presentation records are counted but not
/// formatted. Mandatory control records use [`MAX_MANDATORY_EVENTS`]
/// instead and never consume this budget.
pub const MAX_REPORT_EVENTS: usize = 1_024;

/// M0-TEST: exact encoded byte budget shared by presentation and mandatory
/// lines. Presentation retention uses whatever remains after mandatory
/// lines; the oldest presentation lines are evicted first when mandatory
/// lines need space. Mandatory lines alone are bounded by
/// [`MAX_MANDATORY_BYTES`].
pub const MAX_REPORT_BYTES: usize = 262_144;

/// M0-TEST: reserved count for mandatory control records (outcomes and the
/// terminal event). Presentation pressure can never consume this reserve.
pub const MAX_MANDATORY_EVENTS: usize = 256;

/// M0-TEST: finite encoded-byte budget for mandatory control lines,
/// measured on the exact formatted line. It covers the M0 worst case (64
/// tool-finished payloads at the 262,144-byte output budget, percent-encoded
/// at three characters per byte) with headroom. Exceeding it refuses the
/// report with an explicit operation error, never a silent drop.
pub const MAX_MANDATORY_BYTES: usize = 64 * 1024 * 1024;

/// Terminal report for one headless task.
pub struct HeadlessReport {
    /// Host-issued run id, for stderr diagnostics.
    pub run: String,
    /// Stdout lines: sequenced event lines plus one trailing result line.
    pub lines: Vec<String>,
    /// Terminal run outcome.
    pub outcome: RunOutcome,
    /// Tool-finished outcomes with `Denied` status.
    pub denied_calls: usize,
    /// `ToolStarted` events observed (must be 0 on the denial path).
    pub tool_started: usize,
    /// `ApprovalRequired` events observed (must be 0 on the denial path).
    pub approval_required: usize,
    /// `ToolFinished` events observed.
    pub tool_finished: usize,
    /// True when the runtime reported content truncation or presentation records
    /// were dropped or evicted to keep the report within
    /// [`MAX_REPORT_EVENTS`]/[`MAX_REPORT_BYTES`]. Mandatory
    /// control records are never dropped; exceeding their reserve refuses
    /// the report with [`HeadlessError::Operation`] instead. The counters
    /// and outcome still describe every observed event.
    pub truncated: bool,
    /// Process exit code per the mapping documented above.
    pub exit_code: i32,
}

/// Entry-point failure with two deliberately distinct classes so the caller
/// can map usage mistakes to exit code 2 and operational failures to exit
/// code 1. Messages are static or runtime-generated but never echo raw argv
/// bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessError {
    /// The caller supplied invalid input (empty, oversize, or non-UTF-8).
    Usage(String),
    /// The run was accepted but did not complete operationally (runtime
    /// setup, rejected submit, watchdog expiry, closed channel).
    Operation(String),
}

impl HeadlessError {
    /// Process exit code for usage mistakes.
    pub const USAGE_EXIT_CODE: i32 = 2;
    /// Process exit code for operational failures.
    pub const OPERATION_EXIT_CODE: i32 = 1;

    /// Returns true when the failure is a usage mistake (exit code 2).
    #[must_use]
    pub fn is_usage(&self) -> bool {
        matches!(self, Self::Usage(_))
    }

    /// Returns the diagnostic message.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Usage(message) | Self::Operation(message) => message,
        }
    }

    /// Returns the process exit code: 2 for usage, 1 for operation.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => Self::USAGE_EXIT_CODE,
            Self::Operation(_) => Self::OPERATION_EXIT_CODE,
        }
    }
}

impl fmt::Display for HeadlessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for HeadlessError {}

/// Maps a terminal outcome (plus denial count) to a process exit code.
#[must_use]
pub fn exit_code_for(outcome: RunOutcome, denied_calls: usize) -> i32 {
    match outcome {
        RunOutcome::Completed if denied_calls == 0 => 0,
        RunOutcome::Completed => 3,
        RunOutcome::Failed | RunOutcome::Refused => 1,
        RunOutcome::Cancelled => 4,
        RunOutcome::LimitReached => 5,
    }
}

/// Lowercase wire name for a run outcome (no `Debug` formatting).
#[must_use]
pub fn outcome_name(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Completed => "completed",
        RunOutcome::Refused => "refused",
        RunOutcome::Failed => "failed",
        RunOutcome::Cancelled => "cancelled",
        RunOutcome::LimitReached => "limit-reached",
    }
}

/// Reversible machine encoding for free text in `key=value` stdout lines.
///
/// Encodes the UTF-8 bytes of `raw`: bytes in the RFC 3986 unreserved set
/// `A-Z a-z 0-9 - . _ ~` pass through unchanged, and every other byte is
/// written as `%XX` with uppercase hexadecimal digits. The result is ASCII
/// with no raw space, `=`, newline, or ESC byte; every `%` introduces a
/// complete two-digit escape, and [`percent_decode`] restores the original
/// text losslessly. Percent encoding a byte can expand it to three
/// characters.
#[must_use]
pub fn sanitize(raw: &str) -> String {
    percent_encode(raw.as_bytes())
}

/// Failure modes of [`percent_decode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PercentDecodeError {
    /// A `%` was not followed by exactly two hexadecimal digits.
    MalformedEscape,
    /// The decoded byte sequence is not valid UTF-8.
    InvalidUtf8,
}

impl fmt::Display for PercentDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedEscape => formatter.write_str("malformed percent escape"),
            Self::InvalidUtf8 => formatter.write_str("decoded bytes are not valid UTF-8"),
        }
    }
}

impl std::error::Error for PercentDecodeError {}

/// Agent mode for one headless invocation: a validated name plus the tool
/// policy the runtime enforces. `plan`/`build` are built-in; custom names
/// resolve through user configuration by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessMode {
    /// Mode identity echoed in diagnostics (id charset only).
    pub name: String,
    /// True when confirmation-required tools must be denied without
    /// prompting.
    pub read_only: bool,
}

impl HeadlessMode {
    /// Built-in full-capability mode (the default).
    #[must_use]
    pub fn build() -> Self {
        Self {
            name: "build".to_owned(),
            read_only: false,
        }
    }

    /// Built-in read-only planning mode.
    #[must_use]
    pub fn plan() -> Self {
        Self {
            name: "plan".to_owned(),
            read_only: true,
        }
    }

    /// Custom mode with an explicit policy bit.
    #[must_use]
    pub fn custom(name: impl Into<String>, read_only: bool) -> Self {
        Self {
            name: name.into(),
            read_only,
        }
    }
}

/// Submits `task`, drains both event channels to the terminal outcome, and
/// builds the stdout lines plus exit code. Invalid input returns
/// [`HeadlessError::Usage`]; operational failures return
/// [`HeadlessError::Operation`].
#[cfg(any(test, feature = "testing"))]
pub fn run_task(task: &str) -> Result<HeadlessReport, HeadlessError> {
    run_task_with_mode(task, &HeadlessMode::build())
}

/// [`run_task`] in an explicit agent mode. The mode's `read_only` bit rides
/// the submit into the runtime, which denies confirmation-required tools
/// without prompting; automatic reads still execute.
#[cfg(any(test, feature = "testing"))]
pub fn run_task_with_mode(
    task: &str,
    mode: &HeadlessMode,
) -> Result<HeadlessReport, HeadlessError> {
    block_on_with_shutdown(run_task_async(task, mode), SHUTDOWN_TIMEOUT)?
}

/// Counts every observed event and retains a bounded, exactly-sized subset
/// of formatted lines for the report.
#[cfg(any(test, feature = "testing"))]
struct RunConsumer {
    ordering: OrderedEventConsumer,
    transport_over_limit: bool,
    retention: Retention,
    tool_started: usize,
    approval_required: usize,
    tool_finished: usize,
    denied_calls: usize,
}

#[cfg(any(test, feature = "testing"))]
impl RunConsumer {}

/// One formatted stdout record with its per-run sequence for final ordering.
#[cfg(any(test, feature = "testing"))]
struct RetainedLine {
    seq: EventSequence,
    line: String,
}

/// Retention separates mandatory control records from presentation data.
///
/// Mandatory records (`RunStarted`, approvals, tool lifecycle, usage,
/// terminal) are never dropped for presentation pressure: they are bounded
/// only by [`MAX_MANDATORY_EVENTS`]/[`MAX_MANDATORY_BYTES`], and exceeding
/// that finite reserve sets `over_limit` so the caller can refuse the report
/// explicitly instead of dropping a record. Presentation records are bounded
/// by [`MAX_REPORT_EVENTS`] and the exact encoded bytes left under
/// [`MAX_REPORT_BYTES`]; the oldest presentation lines are evicted first
/// when mandatory lines need the space. Formatting happens on receipt, so
/// memory is exactly the sum of the retained encoded lines, including
/// approval args previews and error correlation diagnostics.
#[cfg(any(test, feature = "testing"))]
struct Retention {
    mandatory: Vec<RetainedLine>,
    mandatory_bytes: usize,
    presentation: VecDeque<RetainedLine>,
    presentation_bytes: usize,
    over_limit: bool,
    truncated: bool,
}

#[cfg(any(test, feature = "testing"))]
impl Retention {}

/// Mirrors the runtime transport's control classification: these records are
/// mandatory report content and must never be lost to presentation pressure.
#[cfg(any(test, feature = "testing"))]
fn is_mandatory(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::RunStarted { .. }
            | EventPayload::UserSteered { .. }
            | EventPayload::ChildDelivered(_)
            | EventPayload::ContextReduced { .. }
            | EventPayload::ModelRequestStarted { .. }
            | EventPayload::ModelRequestFinished { .. }
            | EventPayload::ModelResponseDiscarded { .. }
            | EventPayload::ModelRequestRetrying { .. }
            | EventPayload::ApprovalRequired(_)
            | EventPayload::ToolStarted(_)
            | EventPayload::ToolFinished(_)
            | EventPayload::UsageUpdated(_)
            | EventPayload::RunFinished(_)
    )
}

/// Builds the M0-test tool set; [`Runtime::try_new`] validates every
/// registration (revision, duplicate names, schema) before a run can start.
/// Each category is assigned here by the host composition boundary.
#[cfg(any(test, feature = "testing"))]
fn m0_tools() -> Vec<ToolRegistration> {
    vec![
        ToolRegistration::read(Arc::new(FakeTool::read_only())),
        ToolRegistration::mutation(Arc::new(FakeTool::mutation())),
        ToolRegistration::process(Arc::new(FakeTool::command())),
    ]
}

/// Builds the runtime through the fallible constructor so invalid
/// registration is a normal [`HeadlessError::Operation`], never a panic.
#[cfg(any(test, feature = "testing"))]
fn build_runtime(
    limits: Limits,
    provider: Arc<dyn nxa_core::ProviderPort + Send + Sync>,
    tools: Vec<ToolRegistration>,
) -> Result<(Runtime, EventStreams), HeadlessError> {
    Runtime::try_new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider,
        tools,
    )
    .map_err(|error| HeadlessError::Operation(format!("runtime registration failed: {error}")))
}

#[cfg(any(test, feature = "testing"))]
async fn run_task_async(task: &str, mode: &HeadlessMode) -> Result<HeadlessReport, HeadlessError> {
    let limits = nxa_config::SettingsProfile::Benchmark.default_limits();
    let provider: Arc<dyn nxa_core::ProviderPort + Send + Sync> =
        Arc::new(FakeProvider::new(script_for(task)));
    let (runtime, mut streams) = build_runtime(limits, provider, m0_tools())?;
    let submit = SubmitCommand::new(
        RequestId::new("req-headless-1")
            .map_err(|_| HeadlessError::Operation("request id invalid".to_owned()))?,
        SessionId::new("sess-headless-1")
            .map_err(|_| HeadlessError::Operation("session id invalid".to_owned()))?,
        task,
        "m0-test",
    )
    .map_err(|_| {
        HeadlessError::Usage("task input is empty or exceeds the input budget".to_owned())
    })?
    .with_read_only(mode.read_only);
    let started = Instant::now();
    let response = runtime.submit(submit).await;
    if response.reply() != CommandReply::Accepted {
        return Err(HeadlessError::Operation(
            "run submit was not accepted".to_owned(),
        ));
    }
    let run = response
        .run()
        .cloned()
        .expect("accepted submit issues a run");
    let watchdog = watchdog_budget(limits.run_duration.saturating_sub(started.elapsed()));
    finish_run(&runtime, &mut streams, &run, watchdog).await
}

#[cfg(test)]
mod cov_encoding_private;
#[cfg(test)]
mod cov_topup_private;
/// Coverage for the private percent-encoding helpers, so the byte-level
/// contracts `sanitize`/`percent_decode` rely on are pinned without exposing
/// them in the public API. Fixed tables and exhaustive byte iteration only:
/// deterministic, and no clock, filesystem, or process involved.

/// Coverage for the private driver arms that the public M0 composition root
/// cannot reach: the approval counter, the over-limit and empty-eviction
/// retention guards, the bounded cancel/reconcile helpers, and the record
/// formatting arms for previews, progress, provisional usage, non-ephemeral
/// persistence, and the execution/effect/evidence classes no registered fake
/// tool produces.
///
/// Every case is a fixed table, an exhaustively built event, or a
/// synthetic in-memory channel pair: no clock, filesystem, process,
/// randomness, stuck worker, or gate wait is involved.

#[cfg(test)]
mod tests;
