use super::*;
use crate::policy::Policy;
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

fn development_config() -> RuntimeConfig {
    let mut config = quick_config();
    config.policy = Policy::development(&std::env::temp_dir()).expect("test development policy");
    config
}

fn tool_set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn write_candidate() -> CallCandidate {
    candidate("host_write", r#"{"path":"nxa-profile-write"}"#)
}

fn read_candidate() -> CallCandidate {
    candidate("host_read", r#"{"path":"src"}"#)
}

#[test]
#[cfg(unix)]
fn native_operator_mode_never_widens_scoped_or_read_only_runs() {
    let mut config = quick_config();
    config.policy = Policy::unrestricted(&std::env::temp_dir()).unwrap();
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![write_candidate()]),
            FakeProvider::stop_turn("denied"),
            FakeProvider::tool_turn(vec![write_candidate()]),
            FakeProvider::stop_turn("written"),
        ],
        config,
        Duration::ZERO,
    );
    test_rt().block_on(async {
        let scoped = bed.runtime.clone().with_authority(|| true);
        assert_eq!(
            scoped.submit(submit_cmd("scoped")).await.reply(),
            CommandReply::Rejected
        );
        for (name, read_only, count) in [("plan", true, 0), ("operator", false, 1)] {
            let response = bed
                .runtime
                .submit(submit_cmd(name).with_read_only(read_only))
                .await;
            assert_eq!(response.reply(), CommandReply::Accepted);
            let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
            assert_eq!(tool_started_calls(&events).len(), count);
            assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), count);
        }
    });
}

#[test]
fn constrained_allowlist_denies_unlisted_tool_and_other_scopes_are_independent() {
    let script = vec![
        FakeProvider::tool_turn(vec![write_candidate()]),
        FakeProvider::stop_turn("denied"),
        FakeProvider::tool_turn(vec![read_candidate()]),
        FakeProvider::stop_turn("read"),
        FakeProvider::tool_turn(vec![write_candidate()]),
        FakeProvider::stop_turn("write"),
    ];
    let mut bed = bed_with(script, development_config(), Duration::ZERO);
    let read_scope = bed.runtime.clone().constrained(RunConstraints {
        read_only: false,
        delegate: false,
        tools: tool_set(&["host_read"]),
    });
    let wider_scope = bed.runtime.clone().constrained(RunConstraints {
        read_only: false,
        delegate: false,
        tools: tool_set(&["host_read", "host_write"]),
    });
    test_rt().block_on(async {
        let reply = read_scope.submit(submit_cmd("allowlist-denied")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 0);
        assert!(tool_started_calls(&events).is_empty());
        let outcomes = tool_finished_map(&events);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("denied outcome");
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert_eq!(outcome.content(), "unknown tool");

        let reply = wider_scope.submit(submit_cmd("other-scope-read")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 1);
        let outcomes = tool_finished_map(&events);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(
            outcomes.values().next().expect("read outcome").status(),
            ExecutionStatus::Succeeded
        );

        let reply = bed.runtime.submit(submit_cmd("base-runtime-write")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (_, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn read_only_constraint_cannot_be_widened_or_inherited() {
    let script = vec![
        FakeProvider::tool_turn(vec![write_candidate()]),
        FakeProvider::stop_turn("denied"),
        FakeProvider::tool_turn(vec![write_candidate()]),
        FakeProvider::stop_turn("write"),
    ];
    let mut bed = bed_with(script, development_config(), Duration::ZERO);
    let read_only = bed.runtime.clone().constrained(RunConstraints {
        read_only: true,
        delegate: false,
        tools: tool_set(&["host_read", "host_write"]),
    });
    let attempted_widen = read_only.constrained(RunConstraints {
        read_only: false,
        delegate: true,
        tools: tool_set(&["host_write"]),
    });
    test_rt().block_on(async {
        let reply = attempted_widen
            .submit(submit_cmd("readonly-cannot-widen").with_read_only(false))
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        assert!(tool_started_calls(&events).is_empty());
        let outcomes = tool_finished_map(&events);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("read-only denial");
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert_eq!(
            outcome.content(),
            "confirmation required but the run is read-only"
        );

        let reply = bed
            .runtime
            .submit(submit_cmd("base-runtime-after-readonly"))
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (_, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 1);
    });
}

#[cfg(unix)]
#[test]
fn scoped_authority_cannot_use_operator_session_directory_grants() {
    let turn = || FakeProvider::tool_turn(vec![read_candidate_external()]);
    let mut bed = bed_with(
        vec![
            turn(),
            FakeProvider::stop_turn("operator grant recorded"),
            turn(),
            FakeProvider::stop_turn("scoped denied"),
            turn(),
            FakeProvider::stop_turn("operator reused grant"),
        ],
        development_config(),
        Duration::ZERO,
    );
    test_rt().block_on(async {
        let first = bed
            .runtime
            .submit(submit_cmd("operator-session-directory"))
            .await;
        assert_eq!(first.reply(), CommandReply::Accepted);
        let events = collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, call) = find_approval(&events);
        let command = ApproveCommand {
            request: RequestId::new("grant-operator-directory").unwrap(),
            run: first.run().unwrap().clone(),
            approval,
            call,
        };
        assert_eq!(
            bed.runtime.approve_session_directory(command).await.reply(),
            CommandReply::Accepted
        );
        let (_, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 1);
        assert!(
            !bed.runtime
                .shared
                .session_directories
                .lock()
                .unwrap()
                .is_empty(),
            "operator session directory grant exists"
        );

        let scoped = bed
            .runtime
            .clone()
            .constrained(RunConstraints {
                read_only: false,
                delegate: false,
                tools: tool_set(&["host_read"]),
            })
            .with_authority(|| true);
        let reply = scoped.submit(submit_cmd("scoped-session-directory")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 1);
        assert!(tool_started_calls(&events).is_empty());
        assert!(
            !events
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
        let outcomes = tool_finished_map(&events);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("scoped denial");
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert_eq!(
            outcome.content(),
            "confirmation required and no approval handler exists"
        );

        let reply = bed
            .runtime
            .submit(submit_cmd("operator-session-directory-again"))
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(tool_started_calls(&events).len(), 1);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 2);
        assert!(
            !events
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
    });
}

#[cfg(unix)]
fn read_candidate_external() -> CallCandidate {
    candidate("host_read", r#"{"path":"/etc/hosts"}"#)
}

#[test]
fn revocation_during_execution_preserves_effect_but_withholds_content() {
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![read_candidate()]),
            FakeProvider::stop_turn("unused"),
        ],
        quick_config(),
        Duration::ZERO,
    );
    let read = bed.read_tool.clone();
    let runtime = bed
        .runtime
        .with_authority(move || read.executed.load(Ordering::SeqCst) == 0);
    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(submit_cmd("revoke-in-tool")).await.reply(),
            CommandReply::Accepted
        );
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Refused);
        assert_eq!(bed.provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(tool_started_calls(&events).len(), 1);
        let outcomes = tool_finished_map(&events);
        let result = outcomes.values().next().unwrap();
        assert_eq!(result.effect(), EffectState::KnownApplied);
        assert_eq!(result.content(), "tool result withheld after revocation");
        assert!(result.is_truncated());
    });
}

#[test]
fn tool_started_observer_revocation_blocks_tool_execution() {
    use std::sync::atomic::AtomicBool;

    let live = Arc::new(AtomicBool::new(true));
    let observed = Arc::new(AtomicBool::new(false));
    let authority_live = live.clone();
    let observer_live = live.clone();
    let observer_seen = observed.clone();
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![read_candidate()]),
            FakeProvider::stop_turn("unused"),
        ],
        quick_config(),
        Duration::ZERO,
    );
    let runtime = bed
        .runtime
        .clone()
        .with_authority(move || authority_live.load(Ordering::SeqCst))
        .with_event_observer(move |event| {
            if matches!(event.payload(), EventPayload::ToolStarted(_)) {
                observer_seen.store(true, Ordering::SeqCst);
                observer_live.store(false, Ordering::SeqCst);
            }
        });
    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(submit_cmd("observer-revoke")).await.reply(),
            CommandReply::Accepted
        );
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Refused);
        assert!(observed.load(Ordering::SeqCst));
        assert_eq!(bed.provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 0);
        assert_eq!(tool_started_calls(&events).len(), 1);
        let outcomes = tool_finished_map(&events);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("denied outcome");
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert_eq!(
            outcome.content(),
            "dispatch authority changed during persistence"
        );
    });
}

#[test]
fn model_result_after_authority_revoked_cannot_dispatch() {
    use nxa_core::hooks::{HookOutcome, HookPoint, HookRegistration};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    let live = Arc::new(AtomicBool::new(true));
    let hook_live = live.clone();
    let hook = RunHook {
        registration: HookRegistration::with_default_timeout(
            "revoke-after-model",
            HookPoint::AfterModelResponse,
            true,
        )
        .unwrap(),
        invoke: Arc::new(move |_, _, _, _| {
            let live = hook_live.clone();
            Box::pin(async move {
                live.store(false, Ordering::SeqCst);
                Ok(HookOutcome::Continue)
            })
        }),
    };
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![read_candidate()]),
            FakeProvider::stop_turn("must not be requested"),
        ],
        quick_config(),
        Duration::ZERO,
    );
    let authority_live = live.clone();
    let runtime = bed
        .runtime
        .clone()
        .with_authority(move || authority_live.load(Ordering::SeqCst))
        .with_run_hooks(vec![hook])
        .unwrap();
    test_rt().block_on(async {
        let reply = runtime.submit(submit_cmd("revoked-model-result")).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Refused);
        assert_eq!(bed.provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 0);
        assert!(tool_started_calls(&events).is_empty());
        assert!(
            !events
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
        // The response itself was discarded before tool-call ingestion.
        assert!(tool_finished_map(&events).is_empty());
    });
}
