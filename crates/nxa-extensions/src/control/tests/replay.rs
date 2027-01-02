use super::*;

#[test]
fn queued_receipt_gains_one_eventual_run_and_rejects_other_operations() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(1_000).unwrap();
    let mut grant = spec(1_000);
    grant.operations.insert(Operation::QueueAdd);
    grant.expires_ms = 50_000;
    let owner = control.issue_connection(grant).unwrap();
    let _lease = owner
        .lease_session(Operation::SessionCreate, "session")
        .unwrap();
    let target = owner
        .authorize_session(Operation::QueueAdd, "session")
        .unwrap();
    let OperationReceipt::Reserved(ticket) = owner
        .begin_operation(&target, "queued", b"input", None)
        .unwrap()
    else {
        panic!("fresh queue operation");
    };
    ticket.finish(Some((202, b"{}".to_vec()))).unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    control
        .correlate_queued_run(&scope, "queued", "run-1")
        .unwrap();
    let inspected = control.inspect_operation(&scope, "queued").unwrap();
    assert_eq!(inspected.correlation.run.as_deref(), Some("run-1"));
    control
        .correlate_queued_run(&scope, "queued", "run-1")
        .unwrap();
    assert_eq!(
        control.correlate_queued_run(&scope, "queued", "run-2"),
        Err(ControlError::Conflict)
    );

    let submit = owner
        .authorize_session(Operation::RunSubmit, "session")
        .unwrap();
    let OperationReceipt::Reserved(ticket) = owner
        .begin_operation(&submit, "submitted", b"input", None)
        .unwrap()
    else {
        panic!("fresh submit operation");
    };
    ticket.finish(Some((201, b"{}".to_vec()))).unwrap();
    assert_eq!(
        control.correlate_queued_run(&scope, "submitted", "run-3"),
        Err(ControlError::Conflict)
    );
    let OperationReceipt::Reserved(ticket) = owner
        .begin_operation(&target, "queued-after-revoke", b"input", None)
        .unwrap()
    else {
        panic!("fresh second queue operation");
    };
    ticket.finish(Some((202, b"{}".to_vec()))).unwrap();
    assert!(control.revoke(&owner.token));
    control
        .correlate_queued_run(&scope, "queued-after-revoke", "run-late")
        .unwrap();
    let inspected = control
        .inspect_operation(&scope, "queued-after-revoke")
        .unwrap();
    assert_eq!(inspected.correlation.run.as_deref(), Some("run-late"));
    control
        .correlate_queued_run(&scope, "queued", "run-1")
        .unwrap();
}
#[test]
fn connection_receipt_requires_finished_operation_and_original_instance() {
    let control = Arc::new(ExtensionControl::new());
    let owner = control.issue_connection(spec(0)).unwrap();
    let lease = owner
        .lease_session(Operation::SessionCreate, "session")
        .unwrap();
    let target = owner
        .authorize_session(Operation::RunSubmit, "session")
        .unwrap();
    let OperationReceipt::Reserved(ticket) = owner
        .begin_operation(&target, "submit", b"input", None)
        .unwrap()
    else {
        panic!("fresh operation");
    };
    assert_eq!(
        owner.check_delivery(&target, "submit"),
        Err(ControlError::Forbidden)
    );
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    owner.check_delivery(&target, "submit").unwrap();
    let cancel = owner
        .authorize_session(Operation::RunCancel, "session")
        .unwrap();
    assert_eq!(
        owner.check_delivery(&cancel, "submit"),
        Err(ControlError::Forbidden)
    );
    drop(lease);
    let _next = owner
        .lease_session(Operation::SessionCreate, "session")
        .unwrap();
    let rebound = owner
        .authorize_session(Operation::RunSubmit, "session")
        .unwrap();
    assert!(matches!(
        owner.begin_operation(&rebound, "submit", b"input", None),
        Err(ControlError::Forbidden)
    ));
}
#[test]
fn receipts_replay_exact_requests_conflict_on_change_and_bound_retention() {
    let control = Arc::new(ExtensionControl::new());
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: RECEIPT_TTL_MS * 3,
            ..spec(0)
        })
        .unwrap();
    let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
        &token,
        &installation(),
        Operation::RunSubmit,
        "op-1",
        b"same",
    ) else {
        panic!("fresh receipt");
    };
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"same",
        ),
        Err(ControlError::Conflict)
    ));
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"changed",
        ),
        Err(ControlError::Conflict)
    ));
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"same",
        ),
        Ok(OperationReceipt::Replay { status: 201, .. })
    ));
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"changed",
        ),
        Err(ControlError::Conflict)
    ));
    control.set_now(RECEIPT_TTL_MS - 1).unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"same",
        ),
        Ok(OperationReceipt::Replay { .. })
    ));
    control.set_now(RECEIPT_TTL_MS).unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"same",
        ),
        Err(ControlError::Expired)
    ));
    for index in 2..=(MAX_RECEIPTS + 1) {
        let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            &format!("op-{index}"),
            b"x",
        ) else {
            panic!("within budget");
        };
        ticket.finish(Some((201, vec![b'a'; 256]))).unwrap();
    }
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-after-limit",
            b"new",
        ),
        Err(ControlError::Limit)
    ));
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"same",
        ),
        Err(ControlError::Expired)
    ));
    control.set_now(RECEIPT_TTL_MS * 2).unwrap();
    assert!(matches!(
        control.begin_operation(&token, &installation(), Operation::RunSubmit, "op-2", b"x",),
        Err(ControlError::Expired)
    ));
    assert_eq!(control.retained_receipt_count(), 0);
    let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
        &token,
        &installation(),
        Operation::RunSubmit,
        "op-fresh",
        b"fresh",
    ) else {
        panic!("aged tombstones free capacity");
    };
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    assert_eq!(control.retained_receipt_count(), 1);
}
#[test]
fn revocation_retains_host_inspection_for_an_admitted_in_flight_request() {
    let control = Arc::new(ExtensionControl::new());
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::SessionCreate, Operation::RunSubmit]),
            expires_ms: 1_000,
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
    let scoped = control
        .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
        .unwrap();
    let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
        &token,
        &installation(),
        Operation::RunSubmit,
        "submit-1",
        b"body",
    ) else {
        panic!("pending receipt");
    };
    let mut reservation = control.reserve_run(&scoped).unwrap();
    reservation.admit().unwrap();
    assert!(control.revoke(&token));
    let inspected = control.inspect(&token).unwrap();
    assert!(inspected.revoked);
    assert_eq!(inspected.accepted_runs, 1);
    assert_eq!(
        inspected.accepted_operations,
        vec![("submit-1".to_owned(), ReceiptInspection::Pending)]
    );
    assert!(matches!(
        control.discover(&token, &installation()),
        Err(ControlError::Unauthorized)
    ));
    ticket.finish(Some((201, b"accepted".to_vec()))).unwrap();
    let inspected = control.inspect(&token).unwrap();
    assert_eq!(
        inspected.accepted_operations,
        vec![(
            "submit-1".to_owned(),
            ReceiptInspection::Finished { status: 201 }
        )]
    );
    assert!(!control.revoke(&token));
}
#[test]
fn receipt_replay_requires_live_scope_and_exact_installation_and_ids() {
    let control = Arc::new(ExtensionControl::new());
    let token = control.issue(spec(0)).unwrap();
    let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
        &token,
        &installation(),
        Operation::RunSubmit,
        "op-1",
        b"body",
    ) else {
        panic!("fresh receipt");
    };
    assert!(matches!(
        control.begin_operation(
            &token,
            &"b".repeat(64),
            Operation::RunSubmit,
            "op-1",
            b"body",
        ),
        Err(ControlError::Unauthorized)
    ));
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "bad id",
            b"body",
        ),
        Err(ControlError::Invalid)
    ));
    assert!(matches!(
        control.begin_operation(&token, &installation(), Operation::RunSubmit, "op-2", b"",),
        Err(ControlError::Invalid)
    ));
    assert!(control.revoke(&token));
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"body",
        ),
        Err(ControlError::Unauthorized)
    ));
}
#[cfg(unix)]
#[test]
fn durable_reopen_preserves_floors_correlation_and_requires_pending_reconcile() {
    let directory = private_dir("reopen");
    let control = Arc::new(ExtensionControl::open(&directory).unwrap());
    control.set_now(1_000).unwrap();
    let spec = GrantSpec {
        generation: 1,
        operations: BTreeSet::from([
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunCancel,
            Operation::RunSnapshot,
        ]),
        expires_ms: 100_000,
        ..spec(0)
    };
    let token = control.issue(spec.clone()).unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    let normalized = normalized_request(
        Operation::RunSubmit,
        &["session-one"],
        &[("input", "secret prompt body"), ("profile", "extension")],
    )
    .unwrap();
    let OperationReceipt::Reserved(mut ticket) = control
        .begin_operation_correlated(
            &token,
            &installation(),
            Operation::RunSubmit,
            "done-1",
            &normalized,
            OperationCorrelation {
                session: Some("session-one".into()),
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
            run: Some("run-one".into()),
        })
        .unwrap();
    ticket
        .finish(Some((201, b"response body secret".to_vec())))
        .unwrap();
    let text = fs::read_to_string(directory.join("receipts.v1.json")).unwrap();
    assert!(!text.contains(&token));
    assert!(!text.contains("secret prompt body"));
    assert!(!text.contains("response body secret"));
    drop(control);

    let reopened = ExtensionControl::open(&directory).unwrap();
    assert_eq!(reopened.now_ms(), 1_000);
    assert!(matches!(
        reopened.issue(spec.clone()),
        Err(ControlError::Conflict)
    ));
    let done = reopened.inspect_operation(&scope, "done-1").unwrap();
    assert_eq!(done.state, ReceiptInspection::Finished { status: 201 });
    assert_eq!(done.correlation.run.as_deref(), Some("run-one"));
    assert!(reopened.inspect_scope(&scope).unwrap().operations.len() == 1);
    drop(reopened);

    let control = Arc::new(ExtensionControl::open(&directory).unwrap());
    let second = control
        .issue(GrantSpec {
            generation: 2,
            ..spec.clone()
        })
        .unwrap();
    let second_scope = OperationScope {
        generation: 2,
        ..scope.clone()
    };
    let normalized = normalized_request(
        Operation::RunSubmit,
        &["session-two"],
        &[("input", "held"), ("profile", "extension")],
    )
    .unwrap();
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation_correlated(
            &second,
            &installation(),
            Operation::RunSubmit,
            "crash-1",
            &normalized,
            OperationCorrelation {
                session: Some("session-two".into()),
                run: None,
            },
        )
        .unwrap()
    else {
        panic!("pending");
    };
    std::mem::forget(ticket);
    drop(control);
    // Simulate an interrupted process: its pending file survives and the
    // stale lock must be removed by the operator only after inspection.
    fs::remove_file(directory.join("control.lock")).unwrap();

    let reopened = Arc::new(ExtensionControl::open(&directory).unwrap());
    let crashed = reopened
        .inspect_operation(&second_scope, "crash-1")
        .unwrap();
    assert_eq!(crashed.state, ReceiptInspection::Interrupted);
    assert_eq!(crashed.correlation.session.as_deref(), Some("session-two"));
    reopened
        .reconcile_operation(
            &second_scope,
            "crash-1",
            ReconcileOutcome::ObservedEffect,
            OperationCorrelation {
                session: None,
                run: Some("run-found".into()),
            },
        )
        .unwrap();
    drop(reopened);
    let reopened = ExtensionControl::open(&directory).unwrap();
    let reconciled = reopened
        .inspect_operation(&second_scope, "crash-1")
        .unwrap();
    assert_eq!(
        reconciled.state,
        ReceiptInspection::Reconciled {
            outcome: ReconcileOutcome::ObservedEffect
        }
    );
    assert_eq!(reconciled.correlation.run.as_deref(), Some("run-found"));
    drop(reopened);
    fs::remove_dir_all(directory).unwrap();
}
#[test]
fn receipt_byte_bounds_refuse_oversized_additions_and_keep_slot_unresolved() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 100_000,
            ..spec(0)
        })
        .unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "big-1",
            b"big-one",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    ticket.finish(Some((201, vec![b'a'; 70 * 1024]))).unwrap();
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "big-2",
            b"big-two",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    assert!(matches!(
        ticket.finish(Some((201, vec![b'b'; 70 * 1024]))),
        Err(ControlError::Limit)
    ));
    assert_eq!(
        control.inspect_operation(&scope, "big-2").unwrap().state,
        ReceiptInspection::Interrupted
    );
}
#[test]
fn global_ledger_receipt_budget_is_bounded_across_scopes() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let mut limited = false;
    for generation in 1..=15u64 {
        let token = control
            .issue(GrantSpec {
                generation,
                operations: BTreeSet::from([Operation::RunSubmit]),
                expires_ms: 100_000,
                ..spec(0)
            })
            .unwrap();
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                &format!("global-{generation}"),
                b"global",
            )
            .unwrap()
        else {
            panic!("pending");
        };
        match ticket.finish(Some((201, vec![b'g'; 70 * 1024]))) {
            Ok(()) => {}
            Err(ControlError::Limit) => {
                limited = true;
                break;
            }
            Err(error) => panic!("unexpected {error:?}"),
        }
    }
    assert!(limited, "aggregate 1 MiB ledger budget must refuse excess");
    let total: usize = control
        .inner
        .lock()
        .unwrap()
        .scopes
        .values()
        .map(|scope| scope.receipt_bytes())
        .sum();
    assert!(total <= MAX_LEDGER_BYTES);
}
#[cfg(unix)]
#[test]
fn durable_issue_retire_reconcile_and_compaction_failures_degrade() {
    use std::os::unix::fs::symlink;

    let directory = private_dir("extra-failures");
    let symlink_path = directory.with_file_name(format!(
        "{}-link",
        directory.file_name().unwrap().to_string_lossy()
    ));
    symlink(&directory, &symlink_path).unwrap();
    assert!(ExtensionControl::open(&symlink_path).is_err());
    fs::remove_file(&symlink_path).unwrap();

    let control = Arc::new(ExtensionControl::open(&directory).unwrap());
    control.set_now(1_000).unwrap();
    control.inner.lock().unwrap().fail_write = Some(WriteFailure::Temp);
    assert!(matches!(
        control.issue(spec(1000)),
        Err(ControlError::Storage)
    ));
    assert!(control.inner.lock().unwrap().degraded);
    drop(control);
    fs::remove_dir_all(&directory).unwrap();

    let directory = private_dir("reconcile-failure");
    let control = Arc::new(ExtensionControl::open(&directory).unwrap());
    control.set_now(100).unwrap();
    let token = control.issue(spec(100)).unwrap();
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "interrupt-1",
            b"body",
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
    control.inner.lock().unwrap().fail_write = Some(WriteFailure::Temp);
    assert!(matches!(
        control.reconcile_operation(
            &scope,
            "interrupt-1",
            ReconcileOutcome::Unknown,
            OperationCorrelation::default()
        ),
        Err(ControlError::Storage)
    ));
    assert_eq!(
        control
            .inspect_operation(&scope, "interrupt-1")
            .unwrap()
            .state,
        ReceiptInspection::Interrupted
    );
    drop(control);
    let reopened = Arc::new(ExtensionControl::open(&directory).unwrap());
    reopened
        .reconcile_operation(
            &scope,
            "interrupt-1",
            ReconcileOutcome::Unknown,
            OperationCorrelation::default(),
        )
        .unwrap();
    reopened.retire_scope(&scope).unwrap();
    drop(reopened);
    fs::remove_dir_all(&directory).unwrap();
}
#[cfg(unix)]
#[test]
fn memory_and_durable_modes_have_parity_for_receipt_lifecycle() {
    let directory = private_dir("parity");
    let memory = Arc::new(ExtensionControl::new());
    let durable = Arc::new(ExtensionControl::open(&directory).unwrap());
    for control in [&memory, &durable] {
        control.set_now(10).unwrap();
    }
    let mut outcomes = Vec::new();
    for control in [&memory, &durable] {
        let token = control
            .issue(GrantSpec {
                expires_ms: 10_000_000,
                ..spec(10)
            })
            .unwrap();
        let normalized = normalized_request(
            Operation::RunSubmit,
            &["session-one"],
            &[("input", "hello"), ("profile", "extension")],
        )
        .unwrap();
        let OperationReceipt::Reserved(mut ticket) = control
            .begin_operation_correlated(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                &normalized,
                OperationCorrelation {
                    session: Some("session-one".into()),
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
                run: Some("run-one".into()),
            })
            .unwrap();
        ticket.finish(Some((201, b"accepted".to_vec()))).unwrap();
        let replay = match control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                &normalized,
            )
            .unwrap()
        {
            OperationReceipt::Replay { status, body } => (status, body),
            OperationReceipt::Reserved(_) => panic!("must replay"),
        };
        let conflict = matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                b"changed",
            ),
            Err(ControlError::Conflict)
        );
        let scope = OperationScope {
            principal: "planner".into(),
            installation: installation(),
            generation: 1,
        };
        let inspection = control.inspect_operation(&scope, "op-1").unwrap();
        control.set_now(10 + RECEIPT_TTL_MS).unwrap();
        let expired = matches!(
            control.begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "op-1",
                &normalized,
            ),
            Err(ControlError::Expired)
        );
        let expired_state = control.inspect_operation(&scope, "op-1").unwrap().state;
        outcomes.push((replay, conflict, inspection, expired, expired_state));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    assert!(outcomes[0].3);
    assert_eq!(outcomes[0].4, ReceiptInspection::Expired);
    drop(durable);
    fs::remove_dir_all(directory).unwrap();
}
#[test]
fn pending_receipts_reserve_response_and_correlation_headroom_before_admission() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 100_000,
            ..spec(0)
        })
        .unwrap();
    let old_base = 96 + "old-1".len() + 32;
    let pending_reserved =
        |id: &str| 96 + id.len() + 32 + RECEIPT_CORRELATION_RESERVE + RECEIPT_RESPONSE_RESERVE;
    let old_body = MAX_RECEIPT_BYTES - old_base - pending_reserved("a") - 500;
    let OperationReceipt::Reserved(old) = control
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
    old.finish(Some((201, vec![b'o'; old_body]))).unwrap();
    let OperationReceipt::Reserved(pending) = control
        .begin_operation(&token, &installation(), Operation::RunSubmit, "a", b"a")
        .unwrap()
    else {
        panic!("pending");
    };
    assert!(matches!(
        control.begin_operation(&token, &installation(), Operation::RunSubmit, "b", b"b",),
        Err(ControlError::Limit)
    ));
    pending
        .finish(Some((201, vec![b'a'; RECEIPT_RESPONSE_RESERVE + 88])))
        .unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert_eq!(
        control.inspect_operation(&scope, "a").unwrap().state,
        ReceiptInspection::Finished { status: 201 }
    );
    assert!(
        control
            .inner
            .lock()
            .unwrap()
            .scopes
            .values()
            .all(|scope| scope.receipt_bytes() <= MAX_RECEIPT_BYTES)
    );
}
#[test]
fn reconciliation_respects_receipt_bounds_atomically() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 10_000_000,
            ..spec(0)
        })
        .unwrap();
    let OperationReceipt::Reserved(interrupted) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "b",
            b"interrupted",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    drop(interrupted);
    let OperationReceipt::Reserved(finished) = control
        .begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "a",
            b"finished",
        )
        .unwrap()
    else {
        panic!("pending");
    };
    let body = MAX_RECEIPT_BYTES - (96 + 1 + 32) - (96 + 1 + 32);
    finished.finish(Some((201, vec![b'a'; body]))).unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert_eq!(
        control
            .reconcile_operation(
                &scope,
                "b",
                ReconcileOutcome::Unknown,
                OperationCorrelation {
                    session: Some("s".repeat(64)),
                    run: Some("r".repeat(64)),
                },
            )
            .unwrap_err(),
        ControlError::Limit
    );
    let inspected = control.inspect_operation(&scope, "b").unwrap();
    assert_eq!(inspected.state, ReceiptInspection::Interrupted);
    assert_eq!(inspected.correlation, OperationCorrelation::default());
    assert_eq!(
        control
            .inner
            .lock()
            .unwrap()
            .scopes
            .get(&scope)
            .unwrap()
            .receipt_bytes(),
        MAX_RECEIPT_BYTES
    );
}
#[test]
fn receipt_read_is_separately_authorized_and_bound_to_exact_scope_and_session() {
    assert_eq!(
        Operation::parse("receipt.read"),
        Some(Operation::ReceiptRead)
    );
    assert_eq!(Operation::ReceiptRead.as_str(), "receipt.read");
    assert!(normalized_request(Operation::ReceiptRead, &[], &[]).is_err());

    let control = Arc::new(ExtensionControl::new());
    control.set_now(10).unwrap();
    let original = control.issue(spec(10)).unwrap();
    control
        .bind_session(
            &original,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();
    let normalized = normalized_request(
        Operation::RunSubmit,
        &["session-one"],
        &[("input", "secret prompt"), ("profile", "extension")],
    )
    .unwrap();
    let OperationReceipt::Reserved(mut ticket) = control
        .begin_operation_correlated(
            &original,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            &normalized,
            OperationCorrelation {
                session: Some("session-one".into()),
                run: None,
            },
        )
        .unwrap()
    else {
        panic!("fresh receipt");
    };
    ticket
        .correlate(OperationCorrelation {
            session: None,
            run: Some("run-one".into()),
        })
        .unwrap();
    ticket
        .finish(Some((201, b"response-body-secret".to_vec())))
        .unwrap();
    assert_eq!(
        control
            .authorize_session(
                &original,
                &installation(),
                Operation::ReceiptRead,
                "session-one"
            )
            .err(),
        Some(ControlError::Forbidden)
    );

    let reader = control
        .issue(GrantSpec {
            generation: 2,
            operations: BTreeSet::from([Operation::ReceiptRead, Operation::SessionRestore]),
            max_sessions: 2,
            expires_ms: 1_000_000,
            ..spec(10)
        })
        .unwrap();
    for session in ["session-one", "session-two"] {
        control
            .bind_session(&reader, &installation(), Operation::SessionRestore, session)
            .unwrap();
    }
    let scoped = control
        .authorize_session(
            &reader,
            &installation(),
            Operation::ReceiptRead,
            "session-one",
        )
        .unwrap();
    let old_scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    let read = scoped.read_receipt(&old_scope, "op-1").unwrap();
    assert_eq!(
        read,
        ReceiptRead {
            state: ReceiptInspection::Finished { status: 201 },
            correlation: Some(OperationCorrelation {
                session: Some("session-one".into()),
                run: Some("run-one".into()),
            }),
        }
    );
    let debug = format!("{read:?}");
    assert!(!debug.contains("response-body-secret"));
    assert!(!debug.contains("secret prompt"));

    let other_session = control
        .authorize_session(
            &reader,
            &installation(),
            Operation::ReceiptRead,
            "session-two",
        )
        .unwrap();
    assert_eq!(
        other_session.read_receipt(&old_scope, "op-1").unwrap_err(),
        ControlError::Forbidden
    );
    assert_eq!(
        scoped
            .read_receipt(
                &OperationScope {
                    principal: "intruder".into(),
                    ..old_scope.clone()
                },
                "op-1"
            )
            .unwrap_err(),
        ControlError::Forbidden
    );
    assert_eq!(
        scoped
            .read_receipt(
                &OperationScope {
                    installation: "b".repeat(64),
                    ..old_scope.clone()
                },
                "op-1"
            )
            .unwrap_err(),
        ControlError::Forbidden
    );
    assert_eq!(
        scoped
            .read_receipt(
                &OperationScope {
                    generation: 99,
                    ..old_scope.clone()
                },
                "op-1"
            )
            .unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        scoped.read_receipt(&old_scope, "missing").unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        scoped.read_receipt(&old_scope, "bad id").unwrap_err(),
        ControlError::Invalid
    );

    let other_project = control
        .issue(GrantSpec {
            generation: 3,
            project: "project-b".into(),
            operations: BTreeSet::from([Operation::ReceiptRead, Operation::SessionRestore]),
            max_sessions: 1,
            expires_ms: 1_000_000,
            ..spec(10)
        })
        .unwrap();
    control
        .bind_session(
            &other_project,
            &installation(),
            Operation::SessionRestore,
            "session-one",
        )
        .unwrap();
    let project_scoped = control
        .authorize_session(
            &other_project,
            &installation(),
            Operation::ReceiptRead,
            "session-one",
        )
        .unwrap();
    assert_eq!(
        project_scoped.read_receipt(&old_scope, "op-1").unwrap_err(),
        ControlError::Forbidden
    );
}
#[cfg(unix)]
#[test]
fn durable_receipt_read_after_reopen_requires_new_authorized_reader() {
    let directory = private_dir("receipt-read");
    let control = Arc::new(ExtensionControl::open(&directory).unwrap());
    control.set_now(10).unwrap();
    let original = control
        .issue(GrantSpec {
            expires_ms: 1_000_000,
            ..spec(10)
        })
        .unwrap();
    control
        .bind_session(
            &original,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();
    let normalized = normalized_request(
        Operation::RunSubmit,
        &["session-one"],
        &[("input", "durable secret prompt"), ("profile", "extension")],
    )
    .unwrap();
    let OperationReceipt::Reserved(mut ticket) = control
        .begin_operation_correlated(
            &original,
            &installation(),
            Operation::RunSubmit,
            "op-durable",
            &normalized,
            OperationCorrelation {
                session: Some("session-one".into()),
                run: None,
            },
        )
        .unwrap()
    else {
        panic!("fresh durable receipt");
    };
    ticket
        .correlate(OperationCorrelation {
            session: None,
            run: Some("run-durable".into()),
        })
        .unwrap();
    ticket
        .finish(Some((201, b"durable-body-secret".to_vec())))
        .unwrap();
    let ledger = fs::read_to_string(directory.join("receipts.v1.json")).unwrap();
    assert!(!ledger.contains("durable-body-secret"));
    assert!(!ledger.contains("durable secret prompt"));
    drop(control);

    let reopened = Arc::new(ExtensionControl::open(&directory).unwrap());
    let reader = reopened
        .issue(GrantSpec {
            generation: 2,
            operations: BTreeSet::from([Operation::ReceiptRead, Operation::SessionRestore]),
            max_sessions: 1,
            expires_ms: 1_000_000,
            ..spec(10)
        })
        .unwrap();
    reopened
        .bind_session(
            &reader,
            &installation(),
            Operation::SessionRestore,
            "session-one",
        )
        .unwrap();
    let scoped = reopened
        .authorize_session(
            &reader,
            &installation(),
            Operation::ReceiptRead,
            "session-one",
        )
        .unwrap();
    let old_scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert_eq!(
        scoped.read_receipt(&old_scope, "op-durable").unwrap(),
        ReceiptRead {
            state: ReceiptInspection::Finished { status: 201 },
            correlation: Some(OperationCorrelation {
                session: Some("session-one".into()),
                run: Some("run-durable".into()),
            }),
        }
    );
    drop(scoped);
    drop(reopened);
    fs::remove_dir_all(&directory).unwrap();
}
