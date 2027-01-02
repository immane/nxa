use super::*;

#[test]
fn session_ownership_is_separate_from_identity_and_quota_is_reserved() {
    let control = Arc::new(ExtensionControl::new());
    let first = control.issue(spec(0)).unwrap();
    let second = control
        .issue(GrantSpec {
            principal: "planner-two".into(),
            ..spec(0)
        })
        .unwrap();
    control
        .bind_session(
            &first,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();
    assert!(matches!(
        control.bind_session(
            &first,
            &installation(),
            Operation::SessionCreate,
            "session-two",
        ),
        Err(ControlError::Limit)
    ));
    assert!(matches!(
        control.authorize_session(&first, &installation(), Operation::RunSubmit, "session-two",),
        Err(ControlError::Forbidden)
    ));
    assert!(matches!(
        control.authorize_session(
            &second,
            &installation(),
            Operation::RunSubmit,
            "session-one",
        ),
        Err(ControlError::Forbidden)
    ));
    let scoped = control
        .authorize_session(&first, &installation(), Operation::RunSubmit, "session-one")
        .unwrap();
    let mut one = control.reserve_run(&scoped).unwrap();
    let mut two = control.reserve_run(&scoped).unwrap();
    assert!(matches!(
        control.reserve_run(&scoped),
        Err(ControlError::Limit)
    ));
    one.admit().unwrap();
    two.admit().unwrap();
    assert!(matches!(
        control.reserve_run(&scoped),
        Err(ControlError::Limit)
    ));
    assert_eq!(
        control
            .discover(&first, &installation())
            .unwrap()
            .accepted_runs,
        2
    );
}
#[test]
fn stale_run_reservations_cannot_operate_on_a_rebound_session() {
    let control = Arc::new(ExtensionControl::new());
    let token = control
        .issue(GrantSpec {
            max_runs: 4,
            ..spec(0)
        })
        .unwrap();
    control
        .bind_session(
            &token,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();
    let stale_scoped = control
        .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
        .unwrap();
    let mut stale_admitted = control.reserve_run(&stale_scoped).unwrap();
    stale_admitted.admit().unwrap();
    let mut stale_pending = control.reserve_run(&stale_scoped).unwrap();
    control.release_session(&token, "session-one");
    control
        .bind_session(
            &token,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();
    let fresh_scoped = control
        .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
        .unwrap();
    let mut fresh_admitted = control.reserve_run(&fresh_scoped).unwrap();
    fresh_admitted.admit().unwrap();
    let fresh_pending = control.reserve_run(&fresh_scoped).unwrap();
    let inspected = control.inspect(&token).unwrap();
    assert_eq!(inspected.accepted_runs, 2);
    assert_eq!(inspected.reserved_runs, 2);

    assert_eq!(stale_pending.admit(), Err(ControlError::Forbidden));
    assert_eq!(
        control.reserve_run(&fresh_scoped).err(),
        Some(ControlError::Limit)
    );
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 2);
    stale_admitted.rollback();
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
    drop(stale_pending);
    assert_eq!(control.inspect(&token).unwrap().reserved_runs, 1);
    drop(fresh_pending);
    assert_eq!(control.inspect(&token).unwrap().reserved_runs, 0);
    assert_eq!(control.inspect(&token).unwrap().accepted_runs, 1);
}
#[test]
fn scope_cap_floor_retirement_and_correlation_lifecycle() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let mut tokens = Vec::with_capacity(MAX_SCOPES);
    for generation in 1..=MAX_SCOPES as u64 {
        tokens.push(
            control
                .issue(GrantSpec {
                    generation,
                    expires_ms: 100_000,
                    ..spec(0)
                })
                .unwrap(),
        );
    }
    assert!(matches!(
        control.issue(GrantSpec {
            generation: 33,
            expires_ms: 100_000,
            ..spec(0)
        }),
        Err(ControlError::Limit)
    ));
    let first_scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert!(!control.inspect_scope(&first_scope).unwrap().retired);
    assert!(matches!(
        control.retire_scope(&first_scope),
        Err(ControlError::Conflict)
    ));
    assert!(control.revoke(&tokens[0]));
    control.retire_scope(&first_scope).unwrap();
    assert!(control.inspect_scope(&first_scope).unwrap().retired);
    assert!(matches!(
        control.issue(GrantSpec {
            generation: 1,
            expires_ms: 100_000,
            ..spec(0)
        }),
        Err(ControlError::Conflict)
    ));
    let replacement = control
        .issue(GrantSpec {
            principal: "other-principal".into(),
            generation: 1,
            expires_ms: 100_000,
            ..spec(0)
        })
        .unwrap();
    assert!(control.discover(&replacement, &installation()).is_ok());

    let token = tokens[MAX_SCOPES - 1].clone();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: MAX_SCOPES as u64,
    };
    let OperationReceipt::Reserved(mut ticket) = control
        .begin_operation_correlated(
            &token,
            &installation(),
            Operation::RunSubmit,
            "corr-1",
            b"normalized",
            OperationCorrelation {
                session: Some("session-one".into()),
                run: None,
            },
        )
        .unwrap()
    else {
        panic!("new receipt");
    };
    ticket
        .correlate(OperationCorrelation {
            session: None,
            run: Some("run-one".into()),
        })
        .unwrap();
    let pending = control.inspect_operation(&scope, "corr-1").unwrap();
    assert_eq!(pending.state, ReceiptInspection::Pending);
    assert_eq!(pending.correlation.session.as_deref(), Some("session-one"));
    assert_eq!(pending.correlation.run.as_deref(), Some("run-one"));
    ticket.finish(Some((201, b"body".to_vec()))).unwrap();
    let finished = control.inspect_operation(&scope, "corr-1").unwrap();
    assert_eq!(finished.state, ReceiptInspection::Finished { status: 201 });
    assert!(matches!(
        control.reconcile_operation(
            &scope,
            "corr-1",
            ReconcileOutcome::Unknown,
            OperationCorrelation::default()
        ),
        Err(ControlError::Conflict)
    ));
    let dropped = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "drop-1",
            b"x",
        )
        .unwrap();
    let OperationReceipt::Reserved(dropped) = dropped else {
        panic!("fresh receipt");
    };
    drop(dropped);
    assert!(control.revoke(&token));
    assert!(matches!(
        control.retire_scope(&scope),
        Err(ControlError::Conflict)
    ));
    control
        .reconcile_operation(
            &scope,
            "drop-1",
            ReconcileOutcome::ObservedEffect,
            OperationCorrelation {
                session: None,
                run: Some("run-two".into()),
            },
        )
        .unwrap();
    let reconciled = control.inspect_operation(&scope, "drop-1").unwrap();
    assert_eq!(
        reconciled.state,
        ReceiptInspection::Reconciled {
            outcome: ReconcileOutcome::ObservedEffect
        }
    );
    assert_eq!(reconciled.correlation.run.as_deref(), Some("run-two"));
    control.retire_scope(&scope).unwrap();
    assert!(control.inspect_scope(&scope).unwrap().retired);
}
#[cfg(unix)]
#[test]
fn durable_write_failures_degrade_and_never_fabricate_success() {
    for failure in [
        WriteFailure::Temp,
        WriteFailure::FileSync,
        WriteFailure::Rename,
        WriteFailure::DirSync,
    ] {
        let directory = private_dir(&format!("write-{failure:?}"));
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(100).unwrap();
        let token = control.issue(spec(100)).unwrap();
        control.inner.lock().unwrap().fail_write = Some(failure);
        let error = match control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "fail-1",
            b"normalized",
        ) {
            Err(error) => error,
            Ok(_) => panic!("durable failure must not reserve"),
        };
        assert_eq!(error, ControlError::Storage);
        assert!(control.inner.lock().unwrap().degraded);
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "fail-1",
                b"normalized",
            ),
            Err(ControlError::Storage)
        ));
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "fail-2",
                b"normalized",
            ),
            Err(ControlError::Storage)
        ));
        assert!(matches!(control.set_now(101), Err(ControlError::Storage)));
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let inspected = reopened.inspect_scope(&scope).unwrap();
        assert!(inspected.operations.iter().all(|operation| {
            operation.operation_id != "fail-1" || operation.state == ReceiptInspection::Interrupted
        }));
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();
    }

    let directory = private_dir("finish-failure");
    let control = Arc::new(ExtensionControl::open(&directory).unwrap());
    control.set_now(100).unwrap();
    let token = control.issue(spec(100)).unwrap();
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "finish-1",
            b"normalized",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    control.inner.lock().unwrap().fail_write = Some(WriteFailure::Rename);
    assert_eq!(
        ticket
            .finish(Some((201, b"success body".to_vec())))
            .unwrap_err(),
        ControlError::Storage
    );
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert_eq!(
        control.inspect_operation(&scope, "finish-1").unwrap().state,
        ReceiptInspection::Interrupted
    );
    drop(control);
    let reopened = ExtensionControl::open(&directory).unwrap();
    assert_eq!(
        reopened
            .inspect_operation(&scope, "finish-1")
            .unwrap()
            .state,
        ReceiptInspection::Interrupted
    );
    drop(reopened);
    fs::remove_dir_all(directory).unwrap();
}
#[test]
fn concurrent_identical_operations_reserve_one_admission() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 100_000,
            ..spec(0)
        })
        .unwrap();
    let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(0);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
    let first = {
        let control = Arc::clone(&control);
        let token = token.clone();
        std::thread::spawn(move || {
            let reserved = control
                .begin_operation(
                    &token,
                    &installation(),
                    Operation::RunSubmit,
                    "same-1",
                    b"same",
                )
                .unwrap();
            entered_tx.send(()).unwrap();
            release_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            match reserved {
                OperationReceipt::Reserved(ticket) => {
                    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
                }
                OperationReceipt::Replay { .. } => panic!("first caller must reserve"),
            }
        })
    };
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "same-1",
            b"same",
        ),
        Err(ControlError::Conflict)
    ));
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "same-1",
            b"changed",
        ),
        Err(ControlError::Conflict)
    ));
    assert!(matches!(
        control.begin_operation(
            &"a".repeat(64),
            &installation(),
            Operation::RunSubmit,
            "same-1",
            b"same",
        ),
        Err(ControlError::Unauthorized)
    ));
    release_tx.send(()).unwrap();
    first.join().unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "same-1",
            b"same",
        ),
        Ok(OperationReceipt::Replay { status: 201, .. })
    ));
    assert_eq!(control.retained_receipt_count(), 1);
}
#[cfg(unix)]
#[test]
fn floor_cap_is_enforced_before_write_and_inconsistent_scopes_fail_open() {
    let directory = private_dir("floor-cap");
    let control = Arc::new(ExtensionControl::open(&directory).unwrap());
    control.set_now(0).unwrap();
    for index in 1..=MAX_FLOORS {
        let installation = format!("{index:064x}");
        let principal = format!("p{index}");
        let token = control
            .issue(GrantSpec {
                principal: principal.clone(),
                installation: installation.clone(),
                generation: 1,
                expires_ms: 1_000_000,
                ..spec(0)
            })
            .unwrap();
        assert!(control.revoke(&token));
        control
            .retire_scope(&OperationScope {
                principal,
                installation,
                generation: 1,
            })
            .unwrap();
    }
    assert!(matches!(
        control.issue(GrantSpec {
            principal: "overflow".into(),
            installation: "f".repeat(64),
            generation: 1,
            expires_ms: 1_000_000,
            ..spec(0)
        }),
        Err(ControlError::Limit)
    ));
    drop(control);
    let reopened = ExtensionControl::open(&directory).unwrap();
    assert_eq!(reopened.inner.lock().unwrap().floors.len(), MAX_FLOORS);
    drop(reopened);
    fs::remove_dir_all(&directory).unwrap();

    let inconsistent = private_dir("inconsistent-scope");
    let filter = "0".repeat(1024);
    let installation = "a".repeat(64);
    let document = format!(
        r#"{{"version":1,"clock_high_water_ms":100,"floors":[{{"principal":"planner","installation":"{installation}","generation":1}}],"scopes":[{{"principal":"planner","installation":"{installation}","generation":2,"project":"p","models":["m"],"allowed_operations":["run.submit"],"max_sessions":1,"max_runs":2,"expires_ms":1000,"expired_operations":"{filter}","receipts":[]}}]}}"#
    );
    fs::write(inconsistent.join("receipts.v1.json"), document).unwrap();
    assert!(ExtensionControl::open(&inconsistent).is_err());
    fs::remove_file(inconsistent.join("receipts.v1.json")).unwrap();
    let no_floor = format!(
        r#"{{"version":1,"clock_high_water_ms":100,"floors":[],"scopes":[{{"principal":"planner","installation":"{installation}","generation":1,"project":"p","models":["m"],"allowed_operations":["run.submit"],"max_sessions":1,"max_runs":2,"expires_ms":1000,"expired_operations":"{filter}","receipts":[]}}]}}"#
    );
    fs::write(inconsistent.join("receipts.v1.json"), no_floor).unwrap();
    assert!(ExtensionControl::open(&inconsistent).is_err());
    fs::remove_dir_all(inconsistent).unwrap();
}
#[cfg(unix)]
#[test]
fn durable_failure_matrix_covers_mutations_and_reopen() {
    for (stage_index, failure) in [
        WriteFailure::Temp,
        WriteFailure::FileSync,
        WriteFailure::Rename,
        WriteFailure::DirSync,
    ]
    .into_iter()
    .enumerate()
    {
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let tag = |name: &str| format!("matrix-{name}-{stage_index}");

        // issue()
        let directory = private_dir(&tag("issue"));
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(100).unwrap();
        control.inner.lock().unwrap().fail_write = Some(failure);
        assert!(matches!(
            control.issue(spec(100)),
            Err(ControlError::Storage)
        ));
        assert!(control.inner.lock().unwrap().degraded);
        drop(control);
        ExtensionControl::open(&directory).unwrap();
        fs::remove_dir_all(directory).unwrap();

        // correlation checkpoint
        let directory = private_dir(&tag("correlate"));
        let (control, token) = durable_test_control(&directory);
        let OperationReceipt::Reserved(mut ticket) = control
            .begin_operation_correlated(
                &token,
                &installation(),
                Operation::RunSubmit,
                "corr-fail",
                b"body",
                OperationCorrelation {
                    session: Some("session-one".into()),
                    run: None,
                },
            )
            .unwrap()
        else {
            panic!("pending");
        };
        control.inner.lock().unwrap().fail_write = Some(failure);
        assert_eq!(
            ticket
                .correlate(OperationCorrelation {
                    session: None,
                    run: Some("run-one".into())
                })
                .unwrap_err(),
            ControlError::Storage
        );
        assert!(control.inner.lock().unwrap().degraded);
        assert_eq!(
            control
                .inspect_operation(&scope, "corr-fail")
                .unwrap()
                .state,
            ReceiptInspection::Interrupted
        );
        drop(ticket);
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        assert_eq!(
            reopened
                .inspect_operation(&scope, "corr-fail")
                .unwrap()
                .state,
            ReceiptInspection::Interrupted
        );
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();

        // finished completion
        let directory = private_dir(&tag("finished"));
        let (control, token) = durable_test_control(&directory);
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "finish-fail",
                b"body",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        control.inner.lock().unwrap().fail_write = Some(failure);
        assert_eq!(
            ticket
                .finish(Some((201, b"success body".to_vec())))
                .unwrap_err(),
            ControlError::Storage
        );
        assert!(control.inner.lock().unwrap().degraded);
        assert_eq!(
            control
                .inspect_operation(&scope, "finish-fail")
                .unwrap()
                .state,
            ReceiptInspection::Interrupted
        );
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        let state = reopened
            .inspect_operation(&scope, "finish-fail")
            .unwrap()
            .state;
        assert!(matches!(
            state,
            ReceiptInspection::Interrupted | ReceiptInspection::Finished { .. }
        ));
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();

        // interrupted transition on drop
        let directory = private_dir(&tag("interrupted"));
        let (control, token) = durable_test_control(&directory);
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "drop-fail",
                b"body",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        control.inner.lock().unwrap().fail_write = Some(failure);
        drop(ticket);
        assert!(control.inner.lock().unwrap().degraded);
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        assert_eq!(
            reopened
                .inspect_operation(&scope, "drop-fail")
                .unwrap()
                .state,
            ReceiptInspection::Interrupted
        );
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();

        // reconcile()
        let directory = private_dir(&tag("reconcile"));
        let (control, token) = durable_test_control(&directory);
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "reconcile-fail",
                b"body",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        drop(ticket);
        control.inner.lock().unwrap().fail_write = Some(failure);
        assert_eq!(
            control
                .reconcile_operation(
                    &scope,
                    "reconcile-fail",
                    ReconcileOutcome::Unknown,
                    OperationCorrelation::default()
                )
                .unwrap_err(),
            ControlError::Storage
        );
        assert!(control.inner.lock().unwrap().degraded);
        assert_eq!(
            control
                .inspect_operation(&scope, "reconcile-fail")
                .unwrap()
                .state,
            ReceiptInspection::Interrupted
        );
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        let state = reopened
            .inspect_operation(&scope, "reconcile-fail")
            .unwrap()
            .state;
        assert!(matches!(
            state,
            ReceiptInspection::Interrupted | ReceiptInspection::Reconciled { .. }
        ));
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();

        // expiry compaction
        let directory = private_dir(&tag("compaction"));
        let (control, token) = durable_test_control(&directory);
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "old-op",
                b"body",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
        control.set_now(RECEIPT_TTL_MS + 1_000).unwrap();
        control.inner.lock().unwrap().fail_write = Some(failure);
        assert!(matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "new-op",
                b"new",
            ),
            Err(ControlError::Storage)
        ));
        assert!(control.inner.lock().unwrap().degraded);
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        let old_state = reopened.inspect_operation(&scope, "old-op").unwrap().state;
        assert!(matches!(
            old_state,
            ReceiptInspection::Expired | ReceiptInspection::Finished { .. }
        ));
        match reopened.inspect_operation(&scope, "new-op") {
            Ok(operation) => assert_eq!(operation.state, ReceiptInspection::Interrupted),
            Err(ControlError::Conflict) => {}
            Err(error) => panic!("unexpected {error:?}"),
        }
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();

        // retire_scope()
        let directory = private_dir(&tag("retire"));
        let (control, token) = durable_test_control(&directory);
        assert!(control.revoke(&token));
        control.inner.lock().unwrap().fail_write = Some(failure);
        assert_eq!(
            control.retire_scope(&scope).unwrap_err(),
            ControlError::Storage
        );
        assert!(control.inner.lock().unwrap().degraded);
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        let _ = reopened.inspect_scope(&scope).unwrap();
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();

        // durable set_now()
        let directory = private_dir(&tag("clock"));
        let control = Arc::new(ExtensionControl::open(&directory).unwrap());
        control.set_now(100).unwrap();
        control.inner.lock().unwrap().fail_write = Some(failure);
        assert_eq!(control.set_now(200).unwrap_err(), ControlError::Storage);
        assert_eq!(control.now_ms(), 100);
        assert!(control.inner.lock().unwrap().degraded);
        drop(control);
        let reopened = ExtensionControl::open(&directory).unwrap();
        assert!(reopened.now_ms() == 100 || reopened.now_ms() == 200);
        reopened.set_now(200).unwrap();
        drop(reopened);
        fs::remove_dir_all(&directory).unwrap();
    }
}
#[test]
fn rejected_correlation_merge_and_tombstone_hits_fail_atomically() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 10_000_000,
            ..spec(0)
        })
        .unwrap();
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation_correlated(
            &token,
            &installation(),
            Operation::RunSubmit,
            "corr-atomic",
            b"body",
            OperationCorrelation {
                session: None,
                run: Some("run-one".into()),
            },
        )
        .unwrap()
    else {
        panic!("pending");
    };
    drop(ticket);
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert!(matches!(
        control.reconcile_operation(
            &scope,
            "corr-atomic",
            ReconcileOutcome::Unknown,
            OperationCorrelation {
                session: Some("session-one".into()),
                run: Some("run-two".into()),
            },
        ),
        Err(ControlError::Conflict)
    ));
    let inspected = control.inspect_operation(&scope, "corr-atomic").unwrap();
    assert_eq!(inspected.correlation.session, None);
    assert_eq!(inspected.correlation.run.as_deref(), Some("run-one"));

    {
        let mut inner = control.inner.lock().unwrap();
        let record = inner.scopes.get_mut(&scope).unwrap();
        record.expired_operations.mark("forced-false-positive");
    }
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "forced-false-positive",
            b"never",
        ),
        Err(ControlError::Expired)
    ));
}
#[test]
fn correlation_checkpoint_reserves_bounds_and_fits_complete_ids() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 10_000_000,
            ..spec(0)
        })
        .unwrap();
    let session = "s".repeat(64);
    let run = "r".repeat(64);
    let OperationReceipt::Reserved(mut ticket) = control
        .begin_operation_correlated(
            &token,
            &installation(),
            Operation::RunSubmit,
            "fits-1",
            b"body",
            OperationCorrelation {
                session: Some(session.clone()),
                run: None,
            },
        )
        .unwrap()
    else {
        panic!("pending");
    };
    ticket
        .correlate(OperationCorrelation {
            session: None,
            run: Some(run.clone()),
        })
        .unwrap();
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    let inspected = control.inspect_operation(&scope, "fits-1").unwrap();
    assert_eq!(
        inspected.correlation.session.as_deref(),
        Some(session.as_str())
    );
    assert_eq!(inspected.correlation.run.as_deref(), Some(run.as_str()));

    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 10_000_000,
            ..spec(0)
        })
        .unwrap();
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "old-1",
            b"old",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    ticket.finish(Some((201, vec![b'a'; 130_742]))).unwrap();
    let result = control.begin_operation_correlated(
        &token,
        &installation(),
        Operation::RunSubmit,
        "new-1",
        b"new",
        OperationCorrelation {
            session: Some(session),
            run: None,
        },
    );
    if let Ok(OperationReceipt::Reserved(mut ticket)) = result {
        assert_eq!(
            ticket
                .correlate(OperationCorrelation {
                    session: None,
                    run: Some(run),
                })
                .unwrap_err(),
            ControlError::Limit
        );
    } else {
        assert!(matches!(result, Err(ControlError::Limit)));
    }
    assert!(
        control
            .inner
            .lock()
            .unwrap()
            .scopes
            .values()
            .all(|scope| scope.receipt_bytes() <= MAX_RECEIPT_BYTES)
    );

    // The pending receipt's initial reservation covers its full
    // correlation and response headroom even when the scope is filled to
    // within that reservation; exceeding the response reserve still fails.
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 10_000_000,
            ..spec(0)
        })
        .unwrap();
    let OperationReceipt::Reserved(mut pending) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "new-1",
            b"new",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    let OperationReceipt::Reserved(fill) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "fill-1",
            b"fill",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    let pending_reserved = 96 + 5 + 32 + RECEIPT_CORRELATION_RESERVE + RECEIPT_RESPONSE_RESERVE;
    let fill_base = 96 + 6 + 32;
    let body = MAX_RECEIPT_BYTES - pending_reserved - fill_base - 64;
    fill.finish(Some((201, vec![b'f'; body]))).unwrap();
    pending
        .correlate(OperationCorrelation {
            session: Some("s".repeat(64)),
            run: Some("r".repeat(64)),
        })
        .unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert_eq!(
        control
            .inner
            .lock()
            .unwrap()
            .scopes
            .values()
            .map(ScopeLedger::receipt_bytes)
            .sum::<usize>(),
        MAX_RECEIPT_BYTES - 64
    );
    assert!(matches!(
        pending.finish(Some((201, vec![b'r'; RECEIPT_RESPONSE_RESERVE + 100]))),
        Err(ControlError::Limit)
    ));
    let inspected = control.inspect_operation(&scope, "new-1").unwrap();
    assert_eq!(inspected.state, ReceiptInspection::Interrupted);
}
