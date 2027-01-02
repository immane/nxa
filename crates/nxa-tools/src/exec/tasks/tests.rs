use super::*;
use nxa_core::{ApprovedScope, CancellationToken, NormalizedArgs, TurnId};
use nxa_schedule::command::{RECORD_LIMIT as RECORDS, RETENTION as TTL};

fn scratch() -> PluginScratch {
    #[cfg(target_os = "macos")]
    let root = PluginScratch::new();
    #[cfg(target_os = "linux")]
    let root = PluginScratch::create(std::env::temp_dir().canonicalize().unwrap(), "nxa-tasks");
    root.unwrap()
}

fn context_with_budget(
    run: &str,
    scope: &str,
    token: CancellationToken,
    output_budget: usize,
) -> ToolContext {
    let deadline = Duration::from_secs(10);
    ToolContext::new(
        output_budget,
        deadline,
        false,
        ApprovedScope::new(scope).unwrap(),
    )
    .unwrap()
    .with_source_scope(SessionId::new("session").unwrap(), RunId::new(run).unwrap())
    .with_control(token, Instant::now() + deadline)
}

fn context(run: &str, scope: &str, token: CancellationToken) -> ToolContext {
    context_with_budget(run, scope, token, 16384)
}

fn invoke(port: &ToolRegistration, ctx: &ToolContext, id: &str, args: Value) -> ToolOutcome {
    let spec = port.port().describe();
    nxa_validation::CompiledSchema::compile(spec.input_schema_json()).unwrap();
    let call = ToolCall::new(
        ctx.run().unwrap().clone(),
        TurnId::new("turn").unwrap(),
        CallId::new(id).unwrap(),
        spec.id().clone(),
        NormalizedArgs::new(args.to_string()).unwrap(),
    );
    port.port().execute(&call, ctx)
}

fn value(outcome: ToolOutcome) -> Value {
    assert_eq!(
        outcome.status(),
        ExecutionStatus::Succeeded,
        "{}",
        outcome.content()
    );
    serde_json::from_str(outcome.content()).unwrap()
}

fn command(script: &str) -> Value {
    json!({"background":true,"argv":["/bin/sh","-c",script]})
}

#[test]
fn cursor_is_absolute_repeatable_and_reports_loss() {
    let mut tail = Tail::default();
    tail.append(&vec![b'a'; TAIL * 2]);
    tail.append(b"end");
    let page = tail.page(0, 10).unwrap();
    assert_eq!(page["discarded"], TAIL + 3);
    assert_eq!(page["next"], TAIL + 13);
    assert_eq!(page, tail.page(0, 10).unwrap());
    assert_eq!(tail.page((2 * TAIL) as u64, 10).unwrap()["text"], "end");
    assert!(tail.page(u64::MAX, 1).is_err());
}

#[test]
fn task_budget_covers_extreme_snapshots_pages_and_identifiers() {
    let max_id = format!("t{:x}", usize::MAX);
    let run = RunId::new("r".repeat(nxa_core::ids::MAX_ID_LEN)).unwrap();
    let call = CallId::new("c".repeat(nxa_core::ids::MAX_ID_LEN)).unwrap();
    let required = minimum_task_budget(&run, &call);
    let receipt = json!({"started":true,"task_id":&max_id}).to_string();
    assert!(receipt.len() <= required);
    static EXTREME_RECORDS: AtomicUsize = AtomicUsize::new(0);
    let task = Task {
        id: max_id.clone(),
        run: run.clone(),
        call: call.clone(),
        notification: None,
        state: Arc::new(Mutex::new(State {
            phase: Phase::Finished(
                Instant::now(),
                json!({"status":"cleanup_failed","exit_code":null,"signal":null}),
            ),
            ..State::default()
        })),
        changed: Arc::new(Condvar::new()),
        _record: Slot::reserve(&EXTREME_RECORDS, 1).unwrap(),
    };
    let snapshot = task.snapshot(&task.state.lock().unwrap()).to_string();
    assert_eq!(snapshot.len(), required);
    let short_run = RunId::new("run").unwrap();
    let short_call = CallId::new("call").unwrap();
    assert_eq!(
        minimum_task_budget(&short_run, &short_call),
        MIN_OUTPUT_BUDGET
    );
    assert_eq!(output_page_size(MIN_OUTPUT_BUDGET - 1), 0);
    assert_eq!(output_page_size(usize::MAX), PAGE);
    for budget in [MIN_OUTPUT_BUDGET, MIN_OUTPUT_BUDGET + 5, 256, 4096] {
        let size = output_page_size(budget);
        assert!(size > 0);
        let page = json!({
            "offset": u64::MAX,
            "next": u64::MAX,
            "end": u64::MAX,
            "discarded": u64::MAX,
            "truncated": false,
            "text": "\u{1}".repeat(size),
        })
        .to_string();
        assert!(page.len() <= budget, "{} > {budget}", page.len());
    }
    let overhead = json!({
        "offset": u64::MAX,
        "next": u64::MAX,
        "end": u64::MAX,
        "discarded": u64::MAX,
        "truncated": false,
        "text": "",
    })
    .to_string();
    assert_eq!(overhead.len(), PAGE_OVERHEAD);
}

#[test]
fn revoked_grant_invalidates_pending_approval_even_if_the_root_still_exists() {
    let granted = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let live = granted.clone();
    let owner = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap()
    .with_authorization(move || live.load(Ordering::Acquire))
    .with_delivery();
    assert!(owner.authorized());
    assert!(owner.schedule().is_some());
    let [exec, _] = owner.tools();
    let ctx = context("parent", "exec:background", CancellationToken::new());
    granted.store(false, Ordering::Release);
    let denied = invoke(&exec, &ctx, "approved", command("exit 0"));
    assert_eq!(denied.status(), ExecutionStatus::Denied);
    assert_eq!(denied.content(), "inactive task scope");
    granted.store(true, Ordering::Release);
    assert!(!owner.authorized());
    assert!(!owner.busy());
}

#[test]
fn unavailable_sandbox_and_foreground_grant_never_reserve() {
    let mut owner = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap();
    Arc::get_mut(&mut owner.0).unwrap().exec.backend =
        Backend::Unavailable(SandboxFailure::Missing);
    let [exec, _] = owner.tools();
    for scope in ["exec:workspace", "exec:background"] {
        let ctx = context("run", scope, CancellationToken::new());
        let denied = invoke(&exec, &ctx, "start", command("exit 0"));
        assert_eq!(denied.status(), ExecutionStatus::Denied);
    }
    assert!(owner.0.registry.lock().unwrap().jobs.is_empty());
    assert!(!owner.busy());
    assert!(owner.close());
}

fn fixture() -> (PluginScratch, SessionTasks) {
    let root = scratch();
    let owner = SessionTasks::new(SessionId::new("session").unwrap(), &root.0, false).unwrap();
    let _guard = session::TEST_PROBE.lock().unwrap();
    assert!(owner.0.exec.sandbox_available());
    (root, owner)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn explicit_wait_claims_before_parent_success_but_status_remains_readable() {
    let (_root, owner) = fixture();
    let owner = owner.with_delivery();
    let schedule = owner.schedule().unwrap();
    schedule.bind(|| panic!("explicit wait must suppress queue delivery"));
    let [exec, control] = owner.tools();
    let ctx = context("run", "exec:background:queue", CancellationToken::new());
    let mut args = command("exit 7");
    args["delivery"] = json!("queue");
    let wrong = context("run", "exec:background", CancellationToken::new());
    assert_eq!(
        invoke(&exec, &wrong, "wrong", args.clone()).status(),
        ExecutionStatus::Denied
    );
    let receipt = value(invoke(&exec, &ctx, "start", args));
    let observer = context("run", "tool:task", CancellationToken::new());
    let wait = || {
        value(invoke(
            &control,
            &observer,
            "wait",
            json!({"action":"wait","task_id":receipt["task_id"]}),
        ))
    };
    let result = wait();
    assert_eq!(result["exit_code"], 7);
    schedule.finish_parent(ctx.run().unwrap(), true);
    assert_eq!(wait(), result);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn concurrent_retries_share_one_owner_and_shutdown_reaps_live_work() {
    let (_root, owner) = fixture();
    let [exec, _] = owner.tools();
    let ctx = context("run", "exec:background", CancellationToken::new());
    let start = || value(invoke(&exec, &ctx, "same", command("/bin/sleep 20 & wait")));
    thread::scope(|scope| {
        let pending = scope.spawn(start);
        assert_eq!(start(), pending.join().unwrap());
    });
    assert!(owner.busy());
    assert!(owner.close());
    assert!(!owner.busy());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn workspace_replacement_cancels_owner_and_denies_new_starts() {
    let (root, owner) = fixture();
    let [exec, _] = owner.tools();
    let ctx = context("run", "exec:background", CancellationToken::new());
    value(invoke(&exec, &ctx, "first", command("exec /bin/sleep 20")));
    let job = owner.0.registry.lock().unwrap().jobs[0].clone();
    let moved = scratch();
    std::fs::rename(&root.0, moved.0.join("original")).unwrap();
    std::fs::create_dir(&root.0).unwrap();
    assert_eq!(
        invoke(&exec, &ctx, "second", command("exit 0")).status(),
        ExecutionStatus::Denied
    );
    let terminal = job
        .wait(Instant::now() + Duration::from_secs(3), None)
        .unwrap();
    assert_eq!(terminal["status"], "cancelled");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn observer_cancellation_does_not_extend_or_cancel_execution() {
    let (_root, owner) = fixture();
    let [exec, control] = owner.tools();
    let ctx = context("parent", "exec:background", CancellationToken::new()).with_control(
        CancellationToken::new(),
        Instant::now() + Duration::from_millis(400),
    );
    let receipt = value(invoke(&exec, &ctx, "start", command("exec /bin/sleep 20")));
    let wait = json!({"action":"wait","task_id":receipt["task_id"]});
    let token = CancellationToken::new();
    let observer = context("observer", "tool:task", token.clone());
    let job = owner.0.registry.lock().unwrap().jobs[0].clone();
    thread::scope(|scope| {
        let waiting =
            scope.spawn(|| job.wait(Instant::now() + Duration::from_secs(2), Some(&observer)));
        token.cancel();
        assert_eq!(waiting.join().unwrap(), Err("wait cancelled"));
    });
    let later = context("later", "tool:task", CancellationToken::new());
    assert_eq!(
        value(invoke(&control, &later, "wait", wait))["status"],
        "timed_out"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn repeated_start_stop_reclaims_capacity_without_replaying_evicted_calls() {
    let (_root, owner) = fixture();
    let [exec, control] = owner.tools();
    let ctx = context("parent", "exec:background", CancellationToken::new());
    let observer = context("observer", "tool:task", CancellationToken::new());
    for index in 0..RECORDS + 2 {
        let receipt = value(invoke(
            &exec,
            &ctx,
            &format!("call{index}"),
            command("exec /bin/sleep 20"),
        ));
        let id = &receipt["task_id"];
        value(invoke(
            &control,
            &observer,
            "stop",
            json!({"action":"stop","task_id":id}),
        ));
        let status = value(invoke(
            &control,
            &observer,
            "wait",
            json!({"action":"wait","task_id":id}),
        ));
        assert_eq!(status["status"], "cancelled");
    }
    assert_eq!(owner.0.registry.lock().unwrap().jobs.len(), RECORDS);
    assert_eq!(
        invoke(&exec, &ctx, "call0", command("exit 0")).status(),
        ExecutionStatus::Denied
    );
    assert!(!owner.busy());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn later_turn_collects_one_exit_and_restore_cannot_see_it() {
    let (root, owner) = fixture();
    let [exec, control] = owner.tools();
    let origin = context("first", "exec:background", CancellationToken::new());
    let observer = context("second", "tool:task", CancellationToken::new());
    let start = || {
        value(invoke(
            &exec,
            &origin,
            "start",
            command("echo x >> count; printf hi; exit 7"),
        ))
    };
    let receipt = start();
    assert_eq!(receipt, start());
    let id = &receipt["task_id"];
    let wait = json!({"task_id":id,"action":"wait"});
    let terminal = value(invoke(&control, &observer, "wait", wait.clone()));
    assert_eq!(terminal["exit_code"], 7);
    assert_eq!(terminal["run"], "first");
    assert_eq!(
        std::fs::read_to_string(root.0.join("count")).unwrap(),
        "x\n"
    );
    assert_eq!(
        value(invoke(
            &control,
            &observer,
            "stop",
            json!({"action":"stop","task_id":id})
        )),
        terminal
    );
    assert_eq!(
        value(invoke(
            &control,
            &observer,
            "output",
            json!({"action":"output","task_id":id})
        ))["text"],
        "hi"
    );
    let other = SessionTasks::new(SessionId::new("session").unwrap(), &root.0, false).unwrap();
    assert_eq!(
        invoke(&other.tools()[1], &observer, "wait", wait).status(),
        ExecutionStatus::Denied
    );
    owner.expire_records(Instant::now() + TTL);
    assert_eq!(
        value(invoke(
            &control,
            &observer,
            "list",
            json!({"action":"list"})
        )),
        json!([])
    );
}

#[test]
fn maintenance_releases_expired_capacity_but_retains_pending_cleanup() {
    static RECORDS_IN_USE: AtomicUsize = AtomicUsize::new(0);
    let owner = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap();
    let now = Instant::now();
    let record = |id: &str, phase| {
        Arc::new(Task {
            id: id.into(),
            run: RunId::new("parent").unwrap(),
            call: CallId::new(id).unwrap(),
            notification: None,
            state: Arc::new(Mutex::new(State {
                phase,
                ..State::default()
            })),
            changed: Arc::new(Condvar::new()),
            _record: Slot::reserve(&RECORDS_IN_USE, 2).unwrap(),
        })
    };
    let pending = record("live", Phase::CleanupPending);
    owner.0.registry.lock().unwrap().jobs.extend([
        record("done", Phase::Finished(now, json!({}))),
        pending.clone(),
    ]);
    owner.expire_records(now + command::RETENTION - TICK);
    assert!(Slot::reserve(&RECORDS_IN_USE, 2).is_err());
    owner.expire_records(now + command::RETENTION);
    let _other_session = Slot::reserve(&RECORDS_IN_USE, 2).unwrap();
    assert!(Slot::reserve(&RECORDS_IN_USE, 2).is_err());
    assert!(owner.busy());
    pending.state.lock().unwrap().phase = Phase::Finished(now, json!({}));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn failed_pipe_setup_still_reaps_the_group() {
    let (_root, owner) = fixture();
    let origin = context("parent", "exec:background", CancellationToken::new());
    let job = Task {
        id: "test".into(),
        run: origin.run().unwrap().clone(),
        call: CallId::new("start").unwrap(),
        notification: None,
        state: Arc::new(Mutex::new(State::default())),
        changed: Arc::new(Condvar::new()),
        _record: Slot::reserve(&HOST_RECORDS, 128).unwrap(),
    };
    let mut child = owner
        .0
        .exec
        .prepare_command(
            &["/bin/sh", "-c", "/bin/sleep 20 & echo ready; wait"],
            None,
            CommandMode::Exec,
        )
        .ok()
        .unwrap()
        .command
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let group = rustix::process::Pid::from_child(&child);
    let mut marker = [0; 6];
    child
        .stdout
        .take()
        .unwrap()
        .read_exact(&mut marker)
        .unwrap();
    assert_eq!(&marker, b"ready\n");
    let result = monitor(
        &mut child,
        &mut [],
        &job.state,
        &job.changed,
        &origin,
        &owner.0.authority,
        None,
    )
    .value;
    assert_eq!(result["status"], "cleanup_failed");
    assert_eq!(result["signal"], 9);
    assert_eq!(
        rustix::process::test_kill_process_group(group),
        Err(rustix::io::Errno::SRCH)
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn flood_both_pipes_at_capacity_then_cancel_and_reap_descendants() {
    let (_root, owner) = fixture();
    let [exec, control] = owner.tools();
    let token = CancellationToken::new();
    let origin = context("first", "exec:background", token.clone());
    let observer = context("second", "tool:task", CancellationToken::new());
    let flood = command("/usr/bin/yes & /usr/bin/yes >&2 & wait");
    let first = value(invoke(&exec, &origin, "a", flood.clone()))["task_id"].clone();
    let second = value(invoke(&exec, &origin, "b", flood.clone()))["task_id"].clone();
    assert_eq!(
        invoke(&exec, &origin, "c", flood).status(),
        ExecutionStatus::Denied
    );
    let observe = |args| value(invoke(&control, &observer, "observe", args));
    assert_eq!(
        observe(json!({"action":"wait","task_id":first,"timeout_ms":0}))["status"],
        "running"
    );
    for id in [&first, &second] {
        for stream in ["stdout", "stderr"] {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let page = observe(json!({"action":"output","task_id":id,"stream":stream}));
                if page["truncated"] == true {
                    assert_eq!(
                        page["end"].as_u64().unwrap() - page["discarded"].as_u64().unwrap(),
                        TAIL as u64
                    );
                    break;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(TICK);
            }
        }
    }
    observe(json!({"action":"stop","task_id":first}));
    assert_eq!(
        observe(json!({"action":"wait","task_id":first}))["status"],
        "cancelled"
    );
    token.cancel();
    assert_eq!(
        observe(json!({"action":"wait","task_id":second}))["status"],
        "cancelled"
    );
    assert!(owner.close());
    assert_eq!(
        invoke(
            &exec,
            &context("new", "exec:background", CancellationToken::new()),
            "late",
            command("exit 0")
        )
        .status(),
        ExecutionStatus::Denied
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn low_budget_is_refused_before_spawn_and_minimum_budget_collects() {
    let (root, owner) = fixture();
    let [exec, control] = owner.tools();
    let run = "run";
    let call = "start";
    let required = minimum_task_budget(&RunId::new(run).unwrap(), &CallId::new(call).unwrap());
    assert!(required > 64);
    let marker = root.0.join("marker");
    let script = "printf started > marker; printf hi; exit 7";
    for budget in [64, required - 1] {
        let ctx = context_with_budget(run, "exec:background", CancellationToken::new(), budget);
        let denied = invoke(&exec, &ctx, call, command(script));
        assert_eq!(
            denied.status(),
            ExecutionStatus::Denied,
            "{}",
            denied.content()
        );
        assert_eq!(denied.effect(), EffectState::NotStarted);
        assert!(!marker.exists());
        assert!(owner.0.registry.lock().unwrap().jobs.is_empty());
    }
    assert!(!owner.busy());
    let ctx = context_with_budget(run, "exec:background", CancellationToken::new(), required);
    let started = invoke(&exec, &ctx, call, command(script));
    assert_eq!(
        started.status(),
        ExecutionStatus::Succeeded,
        "{}",
        started.content()
    );
    assert!(started.content().len() <= required);
    let receipt: Value = serde_json::from_str(started.content()).unwrap();
    let id = receipt["task_id"].clone();
    let observer = context_with_budget(run, "tool:task", CancellationToken::new(), required);
    let waited = invoke(
        &control,
        &observer,
        "wait",
        json!({"action":"wait","task_id":id}),
    );
    assert_eq!(
        waited.status(),
        ExecutionStatus::Succeeded,
        "{}",
        waited.content()
    );
    assert!(waited.content().len() <= required);
    assert!(!waited.is_truncated());
    let terminal: Value = serde_json::from_str(waited.content()).unwrap();
    assert_eq!(terminal["status"], "exited");
    assert_eq!(terminal["exit_code"], 7);
    assert_eq!(terminal["run"], run);
    assert_eq!(terminal["call"], call);
    let mut offset = 0;
    let mut text = String::new();
    loop {
        let page_out = invoke(
            &control,
            &observer,
            "output",
            json!({"action":"output","task_id":id,"offset":offset}),
        );
        assert_eq!(
            page_out.status(),
            ExecutionStatus::Succeeded,
            "{}",
            page_out.content()
        );
        assert!(page_out.content().len() <= required);
        assert!(!page_out.is_truncated());
        let page: Value = serde_json::from_str(page_out.content()).unwrap();
        text.push_str(page["text"].as_str().unwrap());
        let next = page["next"].as_u64().unwrap();
        if next >= page["end"].as_u64().unwrap() {
            break;
        }
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(text, "hi");
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "started");
    assert!(owner.close());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn maximum_identifiers_collect_complete_terminal_snapshot_and_output() {
    let (_root, owner) = fixture();
    let [exec, control] = owner.tools();
    let run = "r".repeat(nxa_core::ids::MAX_ID_LEN);
    let call = "c".repeat(nxa_core::ids::MAX_ID_LEN);
    let required = minimum_task_budget(&RunId::new(&run).unwrap(), &CallId::new(&call).unwrap());
    assert!(required > MIN_OUTPUT_BUDGET);
    let ctx = context_with_budget(&run, "exec:background", CancellationToken::new(), required);
    let started = invoke(&exec, &ctx, &call, command("printf ok; exit 7"));
    assert_eq!(
        started.status(),
        ExecutionStatus::Succeeded,
        "{}",
        started.content()
    );
    assert!(started.content().len() <= required);
    let receipt: Value = serde_json::from_str(started.content()).unwrap();
    let id = receipt["task_id"].clone();
    let observer = context_with_budget(&run, "tool:task", CancellationToken::new(), required);
    let waited = invoke(
        &control,
        &observer,
        "wait",
        json!({"action":"wait","task_id":id}),
    );
    assert_eq!(
        waited.status(),
        ExecutionStatus::Succeeded,
        "{}",
        waited.content()
    );
    assert!(waited.content().len() <= required);
    assert!(!waited.is_truncated());
    let terminal: Value = serde_json::from_str(waited.content()).unwrap();
    assert_eq!(terminal["run"], run);
    assert_eq!(terminal["call"], call);
    assert_eq!(terminal["status"], "exited");
    assert_eq!(terminal["exit_code"], 7);
    let page_out = invoke(
        &control,
        &observer,
        "output",
        json!({"action":"output","task_id":id}),
    );
    assert_eq!(
        page_out.status(),
        ExecutionStatus::Succeeded,
        "{}",
        page_out.content()
    );
    assert!(page_out.content().len() <= required);
    assert!(!page_out.is_truncated());
    let page: Value = serde_json::from_str(page_out.content()).unwrap();
    assert_eq!(page["text"], "ok");
    assert!(owner.close());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn stop_effect_is_not_denied_when_snapshot_exceeds_caller_budget() {
    let (_root, owner) = fixture();
    let [exec, control] = owner.tools();
    let run = "r".repeat(nxa_core::ids::MAX_ID_LEN);
    let call = "c".repeat(nxa_core::ids::MAX_ID_LEN);
    let required = minimum_task_budget(&RunId::new(&run).unwrap(), &CallId::new(&call).unwrap());
    let start = context_with_budget(&run, "exec:background", CancellationToken::new(), required);
    let receipt = value(invoke(&exec, &start, &call, command("exec /bin/sleep 20")));
    let id = receipt["task_id"].clone();
    let tight = context_with_budget(&run, "tool:task", CancellationToken::new(), 64);
    let stopped = invoke(
        &control,
        &tight,
        "stop",
        json!({"action":"stop","task_id":id}),
    );
    assert_eq!(
        stopped.status(),
        ExecutionStatus::Succeeded,
        "{}",
        stopped.content()
    );
    assert_ne!(stopped.effect(), EffectState::NotStarted);
    assert!(stopped.is_truncated());
    assert!(stopped.content().len() <= 64);
    let compact: Value = serde_json::from_str(stopped.content()).unwrap();
    assert!(matches!(
        compact["status"].as_str(),
        Some("stopping" | "cancelled" | "cleanup_pending")
    ));
    let observer = context_with_budget(&run, "tool:task", CancellationToken::new(), required);
    let terminal = value(invoke(
        &control,
        &observer,
        "wait",
        json!({"action":"wait","task_id":id}),
    ));
    assert_eq!(terminal["status"], "cancelled");
    let again = invoke(
        &control,
        &tight,
        "stop",
        json!({"action":"stop","task_id":id}),
    );
    assert_eq!(
        again.status(),
        ExecutionStatus::Succeeded,
        "{}",
        again.content()
    );
    assert_ne!(again.effect(), EffectState::NotStarted);
    assert!(again.is_truncated());
    assert!(owner.close());
}

fn synthetic_task(
    owner: &SessionTasks,
    id: &str,
    phase: Phase<Value>,
    notification: Option<(Arc<Commands>, Arc<Notice>)>,
) -> Arc<Task> {
    static RECORDS_IN_USE: AtomicUsize = AtomicUsize::new(0);
    let task = Arc::new(Task {
        id: id.into(),
        run: RunId::new("run").unwrap(),
        call: CallId::new("call").unwrap(),
        notification,
        state: Arc::new(Mutex::new(State {
            phase,
            ..State::default()
        })),
        changed: Arc::new(Condvar::new()),
        _record: Slot::reserve(&RECORDS_IN_USE, 128).unwrap(),
    });
    owner.0.registry.lock().unwrap().jobs.push(task.clone());
    task
}

fn finish_task(task: &Task) {
    task.state.lock().unwrap().phase = Phase::Finished(
        Instant::now(),
        json!({"status":"exited","exit_code":0,"signal":null}),
    );
}

fn wait_for_marker(path: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "foreground command did not start"
        );
        thread::sleep(TICK);
    }
}

#[test]
fn valid_utf8_pages_never_split_characters_or_drop_bytes() {
    let text = "aé中😀z";
    for size in 1..=text.len() {
        let mut tail = Tail::default();
        tail.append(text.as_bytes());
        let mut offset = 0;
        let mut collected = String::new();
        while offset < tail.end {
            let page = tail.page(offset, size).unwrap();
            assert_eq!(page["offset"].as_u64(), Some(offset));
            let next = page["next"].as_u64().unwrap();
            assert!(next > offset, "size {size} offset {offset}");
            assert!(next <= tail.end);
            let piece = page["text"].as_str().unwrap();
            assert_eq!(piece.len() as u64, next - offset);
            assert!(piece.len() <= size || piece.chars().count() == 1);
            collected.push_str(piece);
            offset = next;
        }
        assert_eq!(collected, text, "size {size}");
        assert_eq!(offset, tail.end);
    }
}

#[test]
fn minimum_budget_pages_valid_utf8_within_escaped_size() {
    let text = "\u{1}é中😀";
    let mut tail = Tail::default();
    tail.append(text.as_bytes());
    assert_eq!(output_page_size(MIN_OUTPUT_BUDGET), 1);
    for size in [1, 2, 3, 4] {
        let mut offset = 0;
        let mut collected = String::new();
        while offset < tail.end {
            let page = tail.page(offset, size).unwrap();
            assert!(
                page.to_string().len() <= PAGE_OVERHEAD + PAGE_ESCAPE_BYTES * size,
                "size {size} offset {offset}"
            );
            let next = page["next"].as_u64().unwrap();
            assert!(next > offset);
            collected.push_str(page["text"].as_str().unwrap());
            offset = next;
        }
        assert_eq!(collected, text, "size {size}");
    }
}

#[test]
fn invalid_utf8_pages_advance_bounded_with_absolute_offsets() {
    let raw = b"a\x80\xf0\x9f\x92\xa9\xe2\x82c\xff";
    let expected = String::from_utf8_lossy(raw).into_owned();
    for size in [1, 2, 3] {
        let mut tail = Tail::default();
        tail.append(raw);
        let mut offset = 0;
        let mut collected = String::new();
        while offset < tail.end {
            let page = tail.page(offset, size).unwrap();
            assert_eq!(page["offset"].as_u64(), Some(offset));
            let next = page["next"].as_u64().unwrap();
            assert!(next > offset, "size {size} offset {offset}");
            assert!(next <= tail.end);
            assert!(
                page.to_string().len() <= PAGE_OVERHEAD + PAGE_ESCAPE_BYTES * size,
                "size {size} offset {offset}"
            );
            collected.push_str(page["text"].as_str().unwrap());
            offset = next;
        }
        assert_eq!(offset, tail.end);
        assert_eq!(collected, expected, "size {size}");
    }
}

#[test]
fn utf8_pages_keep_absolute_offsets_after_tail_retention() {
    let suffix = "é中😀";
    let mut tail = Tail::default();
    tail.append(&vec![b'a'; TAIL + 5]);
    tail.append(suffix.as_bytes());
    let end = (TAIL + 5 + suffix.len()) as u64;
    assert_eq!(tail.end, end);
    let dropped = end - TAIL as u64;
    let first = tail.page(0, 1).unwrap();
    assert_eq!(first["offset"].as_u64(), Some(dropped));
    assert_eq!(first["next"].as_u64(), Some(dropped + 1));
    assert_eq!(first["truncated"], true);
    let mut offset = first["next"].as_u64().unwrap();
    let mut collected = first["text"].as_str().unwrap().to_owned();
    while offset < end {
        let page = tail.page(offset, 1).unwrap();
        assert_eq!(page["offset"].as_u64(), Some(offset));
        assert_eq!(page["truncated"], false);
        let next = page["next"].as_u64().unwrap();
        assert!(next > offset);
        collected.push_str(page["text"].as_str().unwrap());
        offset = next;
    }
    assert_eq!(collected, "a".repeat(TAIL - suffix.len()) + suffix);
    assert_eq!(offset, end);
}

#[test]
fn inspect_shares_list_output_and_stop_with_task_tool() {
    let owner = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap();
    let task = synthetic_task(&owner, "t1", Phase::Running, None);
    task.state.lock().unwrap().pipes[0].append(b"hello \xE2\x82\xAC");
    let [_, control] = owner.tools();
    let observer = context("run", "tool:task", CancellationToken::new());
    let tool = |id: &str, args: Value| {
        let outcome = invoke(&control, &observer, id, args);
        assert_eq!(
            outcome.status(),
            ExecutionStatus::Succeeded,
            "{}",
            outcome.content()
        );
        serde_json::from_str::<Value>(outcome.content()).unwrap()
    };
    let listed = owner.inspect("list", None, None, 0).unwrap();
    assert!(listed.is_array());
    assert_eq!(listed[0]["task_id"], "t1");
    assert_eq!(listed, tool("list", json!({"action":"list"})));
    let page = owner.inspect("output", Some("t1"), None, 0).unwrap();
    assert_eq!(page["text"], "hello €");
    assert_eq!(
        page,
        tool("output", json!({"action":"output","task_id":"t1"}))
    );
    assert_eq!(
        owner
            .inspect("output", Some("t1"), Some("stderr"), 0)
            .unwrap()["text"],
        ""
    );
    let stopped = owner.inspect("stop", Some("t1"), None, 0).unwrap();
    assert_eq!(stopped["task_id"], "t1");
    assert_eq!(stopped["status"], "stopping");
    assert_eq!(
        stopped,
        tool("stop", json!({"action":"stop","task_id":"t1"}))
    );
    finish_task(&task);
}

#[test]
fn inspect_rejects_invalid_fields_and_unexposed_actions() {
    let owner = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap();
    let task = synthetic_task(&owner, "t1", Phase::Running, None);
    for (action, task_id, stream, offset) in [
        ("list", Some("t1"), None, 0),
        ("list", None, Some("stdout"), 0),
        ("list", None, None, 1),
        ("stop", Some("t1"), Some("stdout"), 0),
        ("stop", Some("t1"), None, 1),
        ("stop", None, Some("stdout"), 0),
    ] {
        assert_eq!(
            owner.inspect(action, task_id, stream, offset),
            Err("unexpected argument for task action"),
            "{action}"
        );
    }
    for (action, task_id, stream, expected) in [
        ("stop", None, None, "missing task id"),
        ("output", None, None, "missing task id"),
        ("output", Some("t1"), Some("bogus"), "invalid stream"),
        ("output", Some("missing"), None, "unknown or expired task"),
        ("stop", Some("missing"), None, "unknown or expired task"),
        ("wait", Some("t1"), None, "invalid task action"),
        ("start", Some("t1"), None, "invalid task action"),
        ("", None, None, "invalid task action"),
        ("LIST", None, None, "invalid task action"),
    ] {
        assert_eq!(
            owner.inspect(action, task_id, stream, 0),
            Err(expected),
            "{action}"
        );
    }
    assert!(matches!(task.state.lock().unwrap().phase, Phase::Running));
    assert!(owner.inspect("list", None, None, 0).unwrap().is_array());
    finish_task(&task);
}

#[test]
fn inspect_requires_live_authority_and_open_session() {
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let granted = live.clone();
    let owner = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap()
    .with_authorization(move || granted.load(Ordering::Acquire));
    let task = synthetic_task(&owner, "t1", Phase::Running, None);
    assert!(owner.inspect("list", None, None, 0).is_ok());
    live.store(false, Ordering::Release);
    for (action, id, stream) in [
        ("list", None, None),
        ("output", Some("t1"), None),
        ("stop", Some("t1"), None),
    ] {
        assert_eq!(
            owner.inspect(action, id, stream, 0),
            Err("inactive task scope"),
            "{action}"
        );
    }
    assert!(matches!(task.state.lock().unwrap().phase, Phase::Running));
    live.store(true, Ordering::Release);
    assert!(!owner.authorized());
    assert_eq!(
        owner.inspect("list", None, None, 0),
        Err("inactive task scope")
    );
    finish_task(&task);

    let closed = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap();
    let stopped = synthetic_task(&closed, "t2", Phase::Running, None);
    closed.request_close();
    assert_eq!(closed.inspect("list", None, None, 0), Err("session closed"));
    assert_eq!(
        closed.inspect("output", Some("t2"), None, 0),
        Err("session closed")
    );
    assert_eq!(
        closed.inspect("stop", Some("t2"), None, 0),
        Err("session closed")
    );
    assert!(matches!(
        stopped.state.lock().unwrap().phase,
        Phase::Stopping
    ));
    finish_task(&stopped);

    let marked = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap();
    let running = synthetic_task(&marked, "t3", Phase::Running, None);
    marked.0.registry.lock().unwrap().closed = true;
    assert_eq!(marked.inspect("list", None, None, 0), Err("session closed"));
    assert_eq!(
        marked.inspect("stop", Some("t3"), None, 0),
        Err("session closed")
    );
    assert!(matches!(
        running.state.lock().unwrap().phase,
        Phase::Running
    ));
    finish_task(&running);
}

#[test]
fn inspect_observation_does_not_consume_completion_notification() {
    let commands = Arc::new(Commands::default());
    let run = RunId::new("run").unwrap();
    let notice = commands.register(run.clone(), Delivery::Queue);
    let owner = SessionTasks::new(
        SessionId::new("session").unwrap(),
        &std::env::temp_dir(),
        false,
    )
    .unwrap();
    synthetic_task(
        &owner,
        "t1",
        Phase::Finished(
            Instant::now(),
            json!({"status":"exited","exit_code":0,"signal":null}),
        ),
        Some((commands.clone(), notice.clone())),
    );
    let now = Instant::now();
    let completion = nxa_core::provider::ChildCompletion::new(
        run.clone(),
        nxa_core::RequestId::new("command-t1").unwrap(),
        nxa_core::provider::ChildStatus::Completed,
        "{}".into(),
        false,
    )
    .unwrap();
    commands.complete(&notice, completion, now);
    commands.finish_parent(&run, true);
    let listed = owner.inspect("list", None, None, 0).unwrap();
    assert_eq!(listed[0]["task_id"], "t1");
    let page = owner.inspect("output", Some("t1"), None, 0).unwrap();
    assert_eq!(page["text"], "");
    assert!(notice.offer(now, |_, _| true));
    assert!(!notice.offer(now, |_, _| true));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn foreground_transfer_keeps_one_process_output_and_exit() {
    let (root, owner) = fixture();
    let [exec, control] = owner.tools();
    let session = SessionId::new("session").unwrap();
    let run = RunId::new("run").unwrap();
    let call = CallId::new("call-1").unwrap();
    let ctx = context("run", "exec:workspace", CancellationToken::new());
    let script = "echo $$ >> launches; printf 'before\\n'; : > ready; i=0; while [ ! -f release ] && [ \"$i\" -lt 500 ]; do i=$((i+1)); sleep 0.01; done; echo $$ > finished; printf 'after\\n'; exit 7";
    let receipt = thread::scope(|scope| {
        let foreground = scope.spawn(|| {
            invoke(
                &exec,
                &ctx,
                "call-1",
                json!({"argv":["/bin/sh","-c",script]}),
            )
        });
        wait_for_marker(&root.0.join("ready"));
        let receipt = owner
            .transfer_foreground(&session, &run, &call)
            .expect("transfer");
        assert_eq!(receipt["started"], true);
        let outcome = foreground.join().unwrap();
        assert_eq!(
            outcome.status(),
            ExecutionStatus::Succeeded,
            "{}",
            outcome.content()
        );
        assert_eq!(value(outcome), receipt);
        assert_eq!(
            owner.transfer_foreground(&session, &run, &call).unwrap(),
            receipt,
            "call-identity retries share one receipt"
        );
        let observer = context("observer", "tool:task", CancellationToken::new());
        let task_id = receipt["task_id"].clone();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let page = value(invoke(
                &control,
                &observer,
                "output",
                json!({"action":"output","task_id":task_id}),
            ));
            if page["text"]
                .as_str()
                .is_some_and(|text| text.contains("before"))
            {
                break;
            }
            assert!(Instant::now() < deadline, "pre-transfer output missing");
            thread::sleep(TICK);
        }
        std::fs::write(root.0.join("release"), "").unwrap();
        let terminal = value(invoke(
            &control,
            &observer,
            "wait",
            json!({"action":"wait","task_id":task_id}),
        ));
        assert_eq!(terminal["status"], "exited");
        assert_eq!(terminal["exit_code"], 7);
        assert_eq!(terminal["run"], "run");
        assert_eq!(terminal["call"], "call-1");
        let mut offset = 0;
        let mut text = String::new();
        loop {
            let page = value(invoke(
                &control,
                &observer,
                "output",
                json!({"action":"output","task_id":task_id,"stream":"stdout","offset":offset}),
            ));
            text.push_str(page["text"].as_str().unwrap());
            let next = page["next"].as_u64().unwrap();
            if next >= page["end"].as_u64().unwrap() {
                break;
            }
            offset = next;
        }
        assert_eq!(text, "before\nafter\n");
        assert_eq!(
            std::fs::read(root.0.join("launches")).unwrap(),
            std::fs::read(root.0.join("finished")).unwrap(),
            "the same shell PID must survive the transfer"
        );
        assert_eq!(
            std::fs::read_to_string(root.0.join("launches"))
                .unwrap()
                .lines()
                .count(),
            1,
            "the foreground process is launched once"
        );
        assert_eq!(
            owner
                .inspect("list", None, None, 0)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        receipt
    });
    assert_eq!(receipt["started"], true);
    assert!(owner.close());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn foreground_transfer_requires_exact_identity_and_live_authority() {
    let root = scratch();
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let granted = live.clone();
    let owner = SessionTasks::new(SessionId::new("session").unwrap(), &root.0, false)
        .unwrap()
        .with_authorization(move || granted.load(Ordering::Acquire));
    {
        let _guard = session::TEST_PROBE.lock().unwrap();
        assert!(owner.0.exec.sandbox_available());
    }
    let [exec, _] = owner.tools();
    let session = SessionId::new("session").unwrap();
    let wrong_session = SessionId::new("other").unwrap();
    let run = RunId::new("run").unwrap();
    let call = CallId::new("call-auth").unwrap();
    assert_eq!(
        owner
            .transfer_foreground(&wrong_session, &run, &call)
            .unwrap_err(),
        TransferError::WrongSession
    );
    let token = CancellationToken::new();
    let ctx = context("run", "exec:workspace", token);
    let script = ": > ready; exec /bin/sleep 20";
    let error = thread::scope(|scope| {
        let foreground = scope.spawn(|| {
            invoke(
                &exec,
                &ctx,
                "call-auth",
                json!({"argv":["/bin/sh","-c",script]}),
            )
        });
        wait_for_marker(&root.0.join("ready"));
        assert_eq!(
            owner
                .transfer_foreground(&session, &RunId::new("other").unwrap(), &call)
                .unwrap_err(),
            TransferError::UnknownForeground
        );
        assert_eq!(
            owner
                .transfer_foreground(&session, &run, &CallId::new("other").unwrap())
                .unwrap_err(),
            TransferError::UnknownForeground
        );
        live.store(false, Ordering::Release);
        let error = owner
            .transfer_foreground(&session, &run, &call)
            .unwrap_err();
        assert_eq!(error, TransferError::InactiveScope);
        let outcome = foreground.join().unwrap();
        assert_eq!(
            outcome.status(),
            ExecutionStatus::Cancelled,
            "{}",
            outcome.content()
        );
        error
    });
    assert_eq!(error, TransferError::InactiveScope);
    assert!(owner.close());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn foreground_transfer_refuses_capacity_and_leaves_foreground_running() {
    let (root, owner) = fixture();
    let [exec, _] = owner.tools();
    let background = context("bg", "exec:background", CancellationToken::new());
    for id in ["bg1", "bg2"] {
        assert_eq!(
            value(invoke(
                &exec,
                &background,
                id,
                command("exec /bin/sleep 20")
            ))["started"],
            true
        );
    }
    let token = CancellationToken::new();
    let ctx = context("fg", "exec:workspace", token.clone());
    let session = SessionId::new("session").unwrap();
    let run = RunId::new("fg").unwrap();
    let call = CallId::new("fg-call").unwrap();
    let script = ": > ready; exec /bin/sleep 20";
    let error = thread::scope(|scope| {
        let foreground = scope.spawn(|| {
            invoke(
                &exec,
                &ctx,
                "fg-call",
                json!({"argv":["/bin/sh","-c",script]}),
            )
        });
        wait_for_marker(&root.0.join("ready"));
        let error = owner
            .transfer_foreground(&session, &run, &call)
            .unwrap_err();
        assert_eq!(error, TransferError::Capacity);
        token.cancel();
        let outcome = foreground.join().unwrap();
        assert_eq!(
            outcome.status(),
            ExecutionStatus::Cancelled,
            "{}",
            outcome.content()
        );
        error
    });
    assert_eq!(error, TransferError::Capacity);
    assert_eq!(
        owner
            .inspect("list", None, None, 0)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(owner.close());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn transferred_foreground_preserves_deadline_and_cleanup_owner() {
    let (root, owner) = fixture();
    let [exec, control] = owner.tools();
    let token = CancellationToken::new();
    let deadline = Instant::now() + Duration::from_millis(350);
    let ctx = ToolContext::new(
        16384,
        Duration::from_millis(350),
        false,
        ApprovedScope::new("exec:workspace").unwrap(),
    )
    .unwrap()
    .with_source_scope(
        SessionId::new("session").unwrap(),
        RunId::new("run").unwrap(),
    )
    .with_control(token, deadline);
    let session = SessionId::new("session").unwrap();
    let run = RunId::new("run").unwrap();
    let call = CallId::new("call-deadline").unwrap();
    let script = ": > ready; exec /bin/sleep 20";
    let receipt = thread::scope(|scope| {
        let foreground = scope.spawn(|| {
            invoke(
                &exec,
                &ctx,
                "call-deadline",
                json!({"argv":["/bin/sh","-c",script]}),
            )
        });
        wait_for_marker(&root.0.join("ready"));
        let receipt = owner
            .transfer_foreground(&session, &run, &call)
            .expect("transfer");
        let outcome = foreground.join().unwrap();
        assert_eq!(
            outcome.status(),
            ExecutionStatus::Succeeded,
            "{}",
            outcome.content()
        );
        assert_eq!(value(outcome), receipt);
        receipt
    });
    let observer = context("observer", "tool:task", CancellationToken::new());
    let terminal = value(invoke(
        &control,
        &observer,
        "wait",
        json!({"action":"wait","task_id":receipt["task_id"]}),
    ));
    assert_eq!(terminal["status"], "timed_out");
    assert!(!owner.busy());
    assert!(owner.close());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires an explicitly provisioned Linux sandbox"
)]
fn foreground_exit_wins_without_a_transfer_receipt() {
    let (_root, owner) = fixture();
    let [exec, _] = owner.tools();
    let ctx = context("run", "exec:workspace", CancellationToken::new());
    let outcome = invoke(
        &exec,
        &ctx,
        "call-exit",
        json!({"background":false,"argv":["/bin/sh","-c","printf done; exit 9"]}),
    );
    assert_eq!(outcome.status(), ExecutionStatus::Failed);
    let content = outcome.content();
    assert!(content.contains("exit status 9"), "{content}");
    assert!(content.contains("done"), "{content}");
    let session = SessionId::new("session").unwrap();
    let error = owner
        .transfer_foreground(
            &session,
            &RunId::new("run").unwrap(),
            &CallId::new("call-exit").unwrap(),
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            TransferError::UnknownForeground | TransferError::NotRunning
        ),
        "{error:?}"
    );
    assert!(
        owner
            .inspect("list", None, None, 0)
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!owner.busy());
    assert!(owner.close());
}
