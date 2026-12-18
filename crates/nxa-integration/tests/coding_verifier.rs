#![forbid(unsafe_code)]

//! E28: one deterministic coding verifier exercised through real runtime tool
//! admission. Passing output is host-observed, complete and known applied;
//! denial, uncertain effects, truncation and missing outcomes cannot satisfy
//! the acceptance evidence contract.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use nxa_core::{
    ApproveCommand, CommandReply, DenyCommand, EffectState, EventPayload, Evidence,
    ExecutionStatus, GetSnapshotCommand, Limits, M0_REVISION, RequestId, RunEvent, RunId,
    RunOutcome, ToolCall, ToolContext, ToolId, ToolOutcome, ToolPort, ToolRegistration, ToolSpec,
};
use nxa_fakes::{FakeProvider, stop_turn, tool_turn};
use nxa_runtime::{Policy, Runtime, RuntimeConfig, transport::EventStreams};

const VERIFIER_ARGS: &str = r#"{"revision":"abc123","check":"tests"}"#;
const VERIFIER_OUTPUT: &str = "coding verifier: tests passed at abc123";

#[derive(Clone, Copy)]
enum VerifierBehavior {
    Pass,
    Uncertain,
    Oversized,
}

struct DeterministicVerifier {
    spec: ToolSpec,
    behavior: VerifierBehavior,
    executions: Arc<AtomicUsize>,
}

impl DeterministicVerifier {
    fn new(behavior: VerifierBehavior) -> Self {
        Self {
            spec: ToolSpec::new(
                ToolId::new("coding_verify", M0_REVISION).expect("verifier id"),
                "Run deterministic coding verifier",
                r#"{"type":"object","required":["revision"]}"#,
            )
            .expect("verifier spec"),
            behavior,
            executions: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl ToolPort for DeterministicVerifier {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        self.executions.fetch_add(1, Ordering::SeqCst);
        match self.behavior {
            VerifierBehavior::Pass => ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                VERIFIER_OUTPUT,
                false,
            )
            .expect("pass outcome"),
            VerifierBehavior::Uncertain => ToolOutcome::new(
                ExecutionStatus::Failed,
                EffectState::Unknown,
                Evidence::Uncertain,
                "coding verifier effect is uncertain",
                false,
            )
            .expect("uncertain outcome"),
            VerifierBehavior::Oversized => {
                let budget = context.output_budget_bytes();
                let content = &VERIFIER_OUTPUT[..budget.min(VERIFIER_OUTPUT.len())];
                ToolOutcome::new(
                    ExecutionStatus::Succeeded,
                    EffectState::KnownApplied,
                    Evidence::HostObserved,
                    content,
                    VERIFIER_OUTPUT.len() > budget,
                )
                .expect("truncated outcome")
            }
        }
    }
}

struct Bed {
    runtime: Runtime,
    data: tokio::sync::mpsc::Receiver<RunEvent>,
    control: tokio::sync::mpsc::Receiver<RunEvent>,
    executions: Arc<AtomicUsize>,
}

fn bed(behavior: VerifierBehavior, limits: Limits) -> Bed {
    bed_with_script(
        behavior,
        limits,
        vec![
            tool_turn(vec![common::candidate_with(
                "item-0",
                "prov-ref-0",
                "coding_verify",
                VERIFIER_ARGS,
            )]),
            stop_turn("done"),
        ],
    )
}

fn bed_with_script(
    behavior: VerifierBehavior,
    limits: Limits,
    script: Vec<Vec<nxa_core::ProviderEvent>>,
) -> Bed {
    let tool = Arc::new(DeterministicVerifier::new(behavior));
    let executions = Arc::clone(&tool.executions);
    let provider = Arc::new(FakeProvider::new(script));
    let config = RuntimeConfig {
        limits,
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let (runtime, streams): (Runtime, EventStreams) =
        Runtime::new(config, provider, vec![ToolRegistration::process(tool)]);
    Bed {
        runtime,
        data: streams.data,
        control: streams.control,
        executions,
    }
}

async fn submit(bed: &Bed, tag: &str, read_only: bool) -> RunId {
    let command = common::submit_cmd(tag).with_read_only(read_only);
    let response = bed.runtime.submit(command).await;
    assert_eq!(response.reply(), CommandReply::Accepted);
    response.run().cloned().expect("accepted run id")
}

async fn approval_request(bed: &mut Bed) -> (Vec<RunEvent>, nxa_core::ApprovalNotice) {
    let prelude = common::collect_control_until(&mut bed.control, |event| {
        matches!(event.payload(), EventPayload::ApprovalRequired(_))
    })
    .await;
    let notice = prelude
        .iter()
        .find_map(|event| match event.payload() {
            EventPayload::ApprovalRequired(notice) => Some(notice.clone()),
            _ => None,
        })
        .expect("verifier requests approval");
    (prelude, notice)
}

fn outcomes(
    data: &[RunEvent],
    control: &[RunEvent],
) -> Vec<(ExecutionStatus, EffectState, Evidence, bool)> {
    data.iter()
        .chain(control)
        .filter_map(|event| match event.payload() {
            EventPayload::ToolFinished(info) => Some((
                info.outcome.status(),
                info.outcome.effect(),
                info.outcome.evidence(),
                info.outcome.is_truncated(),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn deterministic_verifier_success_is_host_observed_and_bound_in_snapshot() {
    let rt = common::test_rt();
    rt.block_on(async {
        let mut bed = bed(VerifierBehavior::Pass, Limits::m0_test());
        let run = submit(&bed, "verify-pass", false).await;
        let (mut prelude, notice) = approval_request(&mut bed).await;
        let granted = bed
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-approve").expect("request"),
                approval: notice.approval,
                run: run.clone(),
                call: notice.call,
            })
            .await;
        assert_eq!(granted.reply(), CommandReply::Accepted);
        let (data, mut control, finished) =
            common::drain_until_finished(&mut bed.data, &mut bed.control).await;
        prelude.append(&mut control);
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(
            outcomes(&data, &prelude),
            vec![(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                false
            )]
        );
        assert_eq!(bed.executions.load(Ordering::SeqCst), 1);
        let (reply, snapshot) = bed
            .runtime
            .get_snapshot(GetSnapshotCommand {
                request: RequestId::new("req-snapshot").expect("request"),
                run,
            })
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let snapshot = snapshot.expect("run snapshot");
        let known = snapshot.known_outcomes();
        assert_eq!(known.len(), 1);
        assert_eq!(known[0].status, ExecutionStatus::Succeeded);
        assert_eq!(known[0].effect, EffectState::KnownApplied);
        assert_eq!(known[0].evidence, Evidence::HostObserved);
    });
}

#[test]
fn denial_and_read_only_admission_never_execute_the_verifier() {
    let rt = common::test_rt();
    rt.block_on(async {
        let mut denied = bed(VerifierBehavior::Pass, Limits::m0_test());
        let run = submit(&denied, "verify-deny", false).await;
        let (mut prelude, notice) = approval_request(&mut denied).await;
        let response = denied
            .runtime
            .deny(DenyCommand {
                request: RequestId::new("req-deny").expect("request"),
                approval: notice.approval,
                run,
                call: notice.call,
            })
            .await;
        assert_eq!(response.reply(), CommandReply::Accepted);
        let (data, mut control, finished) =
            common::drain_until_finished(&mut denied.data, &mut denied.control).await;
        prelude.append(&mut control);
        assert!(matches!(
            finished.outcome(),
            RunOutcome::Completed | RunOutcome::Failed
        ));
        assert_eq!(
            outcomes(&data, &prelude),
            vec![(
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                Evidence::HostObserved,
                false
            )]
        );
        assert_eq!(denied.executions.load(Ordering::SeqCst), 0);

        let mut read_only = bed(VerifierBehavior::Pass, Limits::m0_test());
        let _run = submit(&read_only, "verify-read-only", true).await;
        let (data, control, _finished) =
            common::drain_until_finished(&mut read_only.data, &mut read_only.control).await;
        assert_eq!(
            outcomes(&data, &control),
            vec![(
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                Evidence::HostObserved,
                false
            )]
        );
        assert_eq!(read_only.executions.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn uncertain_effect_and_truncated_verifier_output_are_recorded_honestly() {
    let rt = common::test_rt();
    rt.block_on(async {
        let mut uncertain = bed(VerifierBehavior::Uncertain, Limits::m0_test());
        let run = submit(&uncertain, "verify-uncertain", false).await;
        let (mut prelude, notice) = approval_request(&mut uncertain).await;
        let granted = uncertain
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-approve-uncertain").expect("request"),
                approval: notice.approval,
                run,
                call: notice.call,
            })
            .await;
        assert_eq!(granted.reply(), CommandReply::Accepted);
        let (data, mut control, _finished) =
            common::drain_until_finished(&mut uncertain.data, &mut uncertain.control).await;
        prelude.append(&mut control);
        assert_eq!(
            outcomes(&data, &prelude),
            vec![(
                ExecutionStatus::Failed,
                EffectState::Unknown,
                Evidence::Uncertain,
                false
            )]
        );
        assert_eq!(uncertain.executions.load(Ordering::SeqCst), 1);

        let mut limits = Limits::m0_test();
        limits.max_tool_output_bytes = 16;
        let mut truncated = bed(VerifierBehavior::Oversized, limits);
        let run = submit(&truncated, "verify-truncated", false).await;
        let (mut prelude, notice) = approval_request(&mut truncated).await;
        let granted = truncated
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-approve-truncated").expect("request"),
                approval: notice.approval,
                run,
                call: notice.call,
            })
            .await;
        assert_eq!(granted.reply(), CommandReply::Accepted);
        let (data, mut control, _finished) =
            common::drain_until_finished(&mut truncated.data, &mut truncated.control).await;
        prelude.append(&mut control);
        assert_eq!(
            outcomes(&data, &prelude),
            vec![(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                true
            )]
        );
        assert_eq!(truncated.executions.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn cancelled_pending_verifier_leaves_no_recorded_evidence() {
    let rt = common::test_rt();
    rt.block_on(async {
        let mut bed = bed(VerifierBehavior::Pass, Limits::m0_test());
        let run = submit(&bed, "verify-missing", false).await;
        let (mut prelude, _notice) = approval_request(&mut bed).await;
        let cancelled = tokio::time::timeout(
            Duration::from_secs(10),
            bed.runtime.cancel(nxa_core::CancelCommand {
                request: RequestId::new("req-cancel").expect("request"),
                run,
            }),
        )
        .await
        .expect("cancel arrives");
        assert_eq!(cancelled.reply(), CommandReply::Accepted);
        let (data, mut control, _finished) =
            common::drain_until_finished(&mut bed.data, &mut bed.control).await;
        prelude.append(&mut control);
        assert!(
            outcomes(&data, &prelude)
                .iter()
                .all(|(status, ..)| *status != ExecutionStatus::Succeeded),
            "an undecided/cancelled verifier cannot record a passing outcome"
        );
        assert_eq!(bed.executions.load(Ordering::SeqCst), 0);

        let mut missing = bed_with_script(
            VerifierBehavior::Pass,
            Limits::m0_test(),
            vec![stop_turn("nothing ran")],
        );
        let _run = submit(&missing, "verify-missing", false).await;
        let (data, control, _finished) =
            common::drain_until_finished(&mut missing.data, &mut missing.control).await;
        assert!(outcomes(&data, &control).is_empty());
        assert_eq!(missing.executions.load(Ordering::SeqCst), 0);
    });
}
