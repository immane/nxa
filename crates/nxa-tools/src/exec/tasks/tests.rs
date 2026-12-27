use super::*;
use nxa_core::{ApprovedScope, CancellationToken, NormalizedArgs, TurnId};

fn context(run: &str, scope: &str, token: CancellationToken) -> ToolContext {
    let budget = Duration::from_secs(10);
    ToolContext::new(16384, budget, false, ApprovedScope::new(scope).unwrap())
        .unwrap()
        .with_source_scope(SessionId::new("session").unwrap(), RunId::new(run).unwrap())
        .with_control(token, Instant::now() + budget)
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

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
fn fixture() -> (PluginScratch, SessionTasks) {
    let root = PluginScratch::new().unwrap();
    let owner = SessionTasks::new(SessionId::new("session").unwrap(), &root.0, false).unwrap();
    let _guard = session::TEST_PROBE.lock().unwrap();
    assert!(owner.0.exec.sandbox_available());
    (root, owner)
}

#[cfg(target_os = "macos")]
#[test]
fn explicit_wait_claims_before_parent_success_but_status_remains_readable() {
    let (_root, owner) = fixture();
    let owner = owner.with_delivery();
    let schedule = owner.schedule().unwrap();
    schedule.bind(|_| panic!("explicit wait must suppress queue delivery"));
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

#[cfg(target_os = "macos")]
#[test]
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

#[cfg(target_os = "macos")]
#[test]
fn workspace_replacement_cancels_owner_and_denies_new_starts() {
    let (root, owner) = fixture();
    let [exec, _] = owner.tools();
    let ctx = context("run", "exec:background", CancellationToken::new());
    value(invoke(&exec, &ctx, "first", command("exec /bin/sleep 20")));
    let job = owner.0.registry.lock().unwrap().jobs[0].clone();
    let moved = PluginScratch::new().unwrap();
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

#[cfg(target_os = "macos")]
#[test]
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

#[cfg(target_os = "macos")]
#[test]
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

#[cfg(target_os = "macos")]
#[test]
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
    owner.0.registry.lock().unwrap().prune(Instant::now() + TTL);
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

#[cfg(target_os = "macos")]
#[test]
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
