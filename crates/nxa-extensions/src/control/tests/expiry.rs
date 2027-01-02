use super::*;

#[test]
fn grants_bind_installation_generation_expiry_and_revocation() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(10).unwrap();
    let token = control.issue(spec(10)).unwrap();
    assert!(matches!(
        control.discover(&token, &"b".repeat(64)),
        Err(ControlError::Unauthorized)
    ));
    control.set_now(110).unwrap();
    assert!(matches!(
        control.discover(&token, &installation()),
        Err(ControlError::Expired)
    ));
    control.set_now(109).unwrap();
    assert_eq!(
        control
            .discover(&token, &installation())
            .unwrap()
            .generation,
        1
    );
    assert!(
        control
            .issue(GrantSpec {
                generation: 2,
                ..spec(109)
            })
            .is_ok()
    );
    assert!(matches!(
        control.issue(spec(109)),
        Err(ControlError::Conflict)
    ));
    assert!(control.revoke(&token));
    control.set_now(10).unwrap();
    assert!(matches!(
        control.issue(spec(10)),
        Err(ControlError::Conflict)
    ));
    assert!(matches!(
        control.discover(&token, &installation()),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(
        control.authorize(&token, &installation(), Operation::RunSubmit),
        Err(ControlError::Unauthorized)
    ));
}
#[test]
fn a_new_activation_cannot_accept_an_old_token_or_issue_expired_scope() {
    let old = Arc::new(ExtensionControl::new());
    let token = old.issue(spec(0)).unwrap();
    let new = Arc::new(ExtensionControl::new());
    new.set_now(0).unwrap();
    assert!(matches!(
        new.discover(&token, &installation()),
        Err(ControlError::Unauthorized)
    ));
    new.set_now(100).unwrap();
    assert!(matches!(new.issue(spec(0)), Err(ControlError::Expired)));
}
#[test]
fn the_closed_matrix_rejects_absent_operations_and_expired_scopes() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSnapshot]),
            ..spec(0)
        })
        .unwrap();
    assert!(
        control
            .authorize(&token, &installation(), Operation::RunSnapshot)
            .is_ok()
    );
    assert!(matches!(
        control.authorize(&token, &installation(), Operation::RunCancel),
        Err(ControlError::Forbidden)
    ));
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"body",
        ),
        Err(ControlError::Forbidden)
    ));
    control.set_now(100).unwrap();
    assert!(matches!(
        control.authorize(&token, &installation(), Operation::RunSnapshot),
        Err(ControlError::Expired)
    ));
    assert_eq!(Operation::parse("run.observe"), Some(Operation::RunObserve));
    assert_eq!(Operation::parse("queue.add"), Some(Operation::QueueAdd));
    assert_eq!(Operation::parse("run.steer"), Some(Operation::RunSteer));
    assert_eq!(
        Operation::parse("session.restore"),
        Some(Operation::SessionRestore)
    );
    assert!(Operation::parse("approval.decide").is_none());
    assert!(Operation::parse("run.*").is_none());
}
#[test]
fn expiry_is_observed_at_recheck_and_admission_without_stale_clock_input() {
    let control = Arc::new(ExtensionControl::new());
    let token = control.issue(spec(0)).unwrap();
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
    let mut reservation = control.reserve_run(&scoped).unwrap();
    control.set_now(100).unwrap();
    assert!(matches!(reservation.admit(), Err(ControlError::Expired)));
    assert!(matches!(scoped.recheck(), Err(ControlError::Expired)));
    assert!(matches!(
        control.reserve_run(&scoped),
        Err(ControlError::Expired)
    ));
}
#[test]
fn expired_receipts_do_not_starve_another_principal_and_drop_records_interruption() {
    let control = Arc::new(ExtensionControl::new());
    let first = control
        .issue(GrantSpec {
            principal: "planner-one".into(),
            generation: 1,
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: RECEIPT_TTL_MS * 4,
            ..spec(0)
        })
        .unwrap();
    let second = control
        .issue(GrantSpec {
            principal: "planner-two".into(),
            generation: 1,
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: RECEIPT_TTL_MS * 4,
            ..spec(0)
        })
        .unwrap();
    for index in 1..=MAX_RECEIPTS {
        let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
            &first,
            &installation(),
            Operation::RunSubmit,
            &format!("first-{index}"),
            b"first",
        ) else {
            panic!("within first principal budget");
        };
        ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    }
    assert_eq!(control.retained_receipt_count(), MAX_RECEIPTS);
    control.set_now(RECEIPT_TTL_MS).unwrap();
    assert!(matches!(
        control.begin_operation(
            &first,
            &installation(),
            Operation::RunSubmit,
            "first-1",
            b"first",
        ),
        Err(ControlError::Expired)
    ));
    assert_eq!(control.retained_receipt_count(), 0);
    let Ok(OperationReceipt::Reserved(ticket)) = control.begin_operation(
        &second,
        &installation(),
        Operation::RunSubmit,
        "second-1",
        b"second",
    ) else {
        panic!("another principal keeps its own receipt budget");
    };
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    assert_eq!(control.retained_receipt_count(), 1);

    let Ok(OperationReceipt::Reserved(dropped)) = control.begin_operation(
        &first,
        &installation(),
        Operation::RunSubmit,
        "dropped-1",
        b"dropped",
    ) else {
        panic!("fresh interrupted receipt");
    };
    drop(dropped);
    assert_eq!(control.retained_receipt_count(), 2);
    let inspected = control.inspect(&first).unwrap();
    assert!(
        inspected
            .accepted_operations
            .contains(&("dropped-1".to_owned(), ReceiptInspection::Interrupted,))
    );
    assert!(matches!(
        control.begin_operation(
            &first,
            &installation(),
            Operation::RunSubmit,
            "dropped-1",
            b"dropped",
        ),
        Err(ControlError::Conflict)
    ));
    let scope = OperationScope {
        principal: "planner-one".into(),
        installation: installation(),
        generation: 1,
    };
    control.set_now(RECEIPT_TTL_MS * 2).unwrap();
    assert!(matches!(
        control.begin_operation(
            &first,
            &installation(),
            Operation::RunSubmit,
            "dropped-1",
            b"dropped",
        ),
        Err(ControlError::Conflict)
    ));
    let inspected = control.inspect_scope(&scope).unwrap();
    assert!(inspected.operations.iter().any(|operation| {
        operation.operation_id == "dropped-1" && operation.state == ReceiptInspection::Interrupted
    }));
    control
        .reconcile_operation(
            &scope,
            "dropped-1",
            ReconcileOutcome::Unknown,
            OperationCorrelation::default(),
        )
        .unwrap();
    assert_eq!(
        control.retained_receipt_count(),
        1,
        "reconciliation does not free the slot before its resolution TTL"
    );
    control.set_now(RECEIPT_TTL_MS * 3).unwrap();
    assert!(matches!(
        control.begin_operation(
            &first,
            &installation(),
            Operation::RunSubmit,
            "dropped-1",
            b"dropped",
        ),
        Err(ControlError::Expired)
    ));
    assert_eq!(control.retained_receipt_count(), 0);
}
#[cfg(unix)]
#[test]
fn durable_clock_lock_and_document_validation_fail_closed() {
    let directory = private_dir("clock");
    use std::os::unix::fs::PermissionsExt;
    let control = ExtensionControl::open(&directory).unwrap();
    control.set_now(1_000).unwrap();
    assert!(matches!(control.set_now(999), Err(ControlError::Conflict)));
    let token = control
        .issue(GrantSpec {
            expires_ms: 1_500,
            ..spec(0)
        })
        .unwrap();
    control.set_now(1_500).unwrap();
    assert!(matches!(
        control.discover(&token, &installation()),
        Err(ControlError::Expired)
    ));
    assert!(matches!(
        control.set_now(1_400),
        Err(ControlError::Conflict)
    ));
    assert!(matches!(
        control.discover(&token, &installation()),
        Err(ControlError::Expired)
    ));
    assert!(ExtensionControl::open(&directory).is_err());
    drop(control);
    assert!(!directory.join("control.lock").exists());
    let reopened = ExtensionControl::open(&directory).unwrap();
    assert_eq!(reopened.now_ms(), 1_500);
    assert!(matches!(
        reopened.set_now(1_400),
        Err(ControlError::Conflict)
    ));
    drop(reopened);

    let unknown_dir = private_dir("unknown-version");
    fs::write(
        unknown_dir.join("receipts.v1.json"),
        r#"{"version":2,"clock_high_water_ms":0,"floors":[],"scopes":[]}"#,
    )
    .unwrap();
    let before = fs::read(unknown_dir.join("receipts.v1.json")).unwrap();
    assert!(ExtensionControl::open(&unknown_dir).is_err());
    assert_eq!(
        fs::read(unknown_dir.join("receipts.v1.json")).unwrap(),
        before
    );
    assert!(!unknown_dir.join("control.lock").exists());
    fs::write(unknown_dir.join("receipts.v1.json"), "{bad json").unwrap();
    assert!(ExtensionControl::open(&unknown_dir).is_err());
    fs::remove_file(unknown_dir.join("receipts.v1.json")).unwrap();
    fs::set_permissions(&unknown_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(ExtensionControl::open(&unknown_dir).is_err());
    fs::remove_dir_all(unknown_dir).unwrap();
    fs::remove_dir_all(directory).unwrap();
}
#[test]
fn unresolved_entries_retain_capacity_until_reconciled_and_expired() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: RECEIPT_TTL_MS * 5,
            ..spec(0)
        })
        .unwrap();
    let mut tickets = Vec::new();
    for index in 1..=MAX_RECEIPTS {
        let OperationReceipt::Reserved(ticket) = control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                &format!("held-{index}"),
                b"held",
            )
            .unwrap()
        else {
            panic!("fresh pending");
        };
        tickets.push(ticket);
    }
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "overflow",
            b"new",
        ),
        Err(ControlError::Limit)
    ));
    control.set_now(RECEIPT_TTL_MS * 2).unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "overflow",
            b"new",
        ),
        Err(ControlError::Limit)
    ));
    drop(tickets.pop());
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "overflow",
            b"new",
        ),
        Err(ControlError::Limit)
    ));
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    control
        .reconcile_operation(
            &scope,
            "held-32",
            ReconcileOutcome::Unknown,
            OperationCorrelation::default(),
        )
        .unwrap();
    assert!(matches!(
        control.begin_operation(
            &token,
            &installation(),
            Operation::RunSubmit,
            "overflow",
            b"new",
        ),
        Err(ControlError::Limit)
    ));
    control.set_now(RECEIPT_TTL_MS * 3).unwrap();
    assert!(
        control
            .begin_operation(
                &token,
                &installation(),
                Operation::RunSubmit,
                "overflow",
                b"new",
            )
            .is_ok()
    );
}
#[test]
fn newer_generation_retires_old_live_grant_and_delayed_admission() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let old = control.issue(spec(0)).unwrap();
    control
        .bind_session(
            &old,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();
    let scoped = control
        .authorize_session(&old, &installation(), Operation::RunSubmit, "session-one")
        .unwrap();
    let mut reservation = control.reserve_run(&scoped).unwrap();
    let new = control
        .issue(GrantSpec {
            generation: 2,
            expires_ms: 1000,
            ..spec(0)
        })
        .unwrap();
    assert!(matches!(
        control.discover(&old, &installation()),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(
        control.authorize(&old, &installation(), Operation::RunSubmit),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(
        control.authorize_session(&old, &installation(), Operation::RunSubmit, "session-one"),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(
        reservation.admit(),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(scoped.recheck(), Err(ControlError::Unauthorized)));
    let old_scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert!(!control.inspect_scope(&old_scope).unwrap().retired);
    assert!(control.discover(&new, &installation()).is_ok());
}
#[test]
fn expired_receipts_in_other_scopes_free_global_capacity() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let body = MAX_RECEIPT_BYTES - (96 + "old-1".len() + 32);
    for generation in 1..=8u64 {
        let token = control
            .issue(GrantSpec {
                generation,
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
            panic!("fresh scope receipt");
        };
        ticket.finish(Some((201, vec![b'a'; body]))).unwrap();
    }
    let fresh = control
        .issue(GrantSpec {
            principal: "fresh-principal".into(),
            generation: 1,
            operations: BTreeSet::from([Operation::RunSubmit]),
            expires_ms: 10_000_000,
            ..spec(0)
        })
        .unwrap();
    assert!(matches!(
        control.begin_operation(
            &fresh,
            &installation(),
            Operation::RunSubmit,
            "new-1",
            b"new",
        ),
        Err(ControlError::Limit)
    ));
    control.set_now(RECEIPT_TTL_MS + 1).unwrap();
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation(
            &fresh,
            &installation(),
            Operation::RunSubmit,
            "new-1",
            b"new",
        )
        .unwrap()
    else {
        panic!("expired scopes release global capacity");
    };
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    assert_eq!(control.retained_receipt_count(), 1);
}
#[test]
fn retired_generation_cannot_revive_after_memory_clock_rewind() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            generation: 1,
            expires_ms: 100,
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
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    control.set_now(100).unwrap();
    control.retire_scope(&scope).unwrap();
    control.set_now(0).unwrap();
    assert!(matches!(
        control.discover(&token, &installation()),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(
        control.authorize(&token, &installation(), Operation::RunSubmit),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(
        control.authorize_session(&token, &installation(), Operation::RunSubmit, "session-one"),
        Err(ControlError::Unauthorized)
    ));
    assert!(control.inspect_scope(&scope).unwrap().retired);
}
#[test]
fn receipt_read_exposes_safe_states_and_expires_without_redispatch() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(10).unwrap();
    let grant = control
        .issue(GrantSpec {
            operations: BTreeSet::from([
                Operation::SessionCreate,
                Operation::RunSubmit,
                Operation::ReceiptRead,
            ]),
            expires_ms: 10_000_000,
            ..spec(10)
        })
        .unwrap();
    control
        .bind_session(
            &grant,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();
    let scoped = control
        .authorize_session(
            &grant,
            &installation(),
            Operation::ReceiptRead,
            "session-one",
        )
        .unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    let normalized = normalized_request(
        Operation::RunSubmit,
        &["session-one"],
        &[("input", "private prompt"), ("profile", "extension")],
    )
    .unwrap();
    let correlation = OperationCorrelation {
        session: Some("session-one".into()),
        run: None,
    };

    let OperationReceipt::Reserved(pending) = control
        .begin_operation_correlated(
            &grant,
            &installation(),
            Operation::RunSubmit,
            "op-pending",
            &normalized,
            correlation.clone(),
        )
        .unwrap()
    else {
        panic!("fresh pending receipt");
    };
    assert_eq!(
        scoped.read_receipt(&scope, "op-pending").unwrap(),
        ReceiptRead {
            state: ReceiptInspection::Pending,
            correlation: Some(correlation.clone()),
        }
    );
    drop(pending);
    assert_eq!(
        scoped.read_receipt(&scope, "op-pending").unwrap(),
        ReceiptRead {
            state: ReceiptInspection::Interrupted,
            correlation: Some(correlation.clone()),
        }
    );
    control
        .reconcile_operation(
            &scope,
            "op-pending",
            ReconcileOutcome::Unknown,
            OperationCorrelation {
                session: None,
                run: Some("run-reconciled".into()),
            },
        )
        .unwrap();
    assert_eq!(
        scoped.read_receipt(&scope, "op-pending").unwrap(),
        ReceiptRead {
            state: ReceiptInspection::Reconciled {
                outcome: ReconcileOutcome::Unknown,
            },
            correlation: Some(OperationCorrelation {
                session: Some("session-one".into()),
                run: Some("run-reconciled".into()),
            }),
        }
    );

    let OperationReceipt::Reserved(mut finished) = control
        .begin_operation_correlated(
            &grant,
            &installation(),
            Operation::RunSubmit,
            "op-finished",
            &normalized,
            correlation,
        )
        .unwrap()
    else {
        panic!("fresh finished receipt");
    };
    finished
        .correlate(OperationCorrelation {
            session: None,
            run: Some("run-finished".into()),
        })
        .unwrap();
    finished
        .finish(Some((202, b"response-body-secret".to_vec())))
        .unwrap();
    let expected = ReceiptRead {
        state: ReceiptInspection::Finished { status: 202 },
        correlation: Some(OperationCorrelation {
            session: Some("session-one".into()),
            run: Some("run-finished".into()),
        }),
    };
    assert_eq!(
        scoped.read_receipt(&scope, "op-finished").unwrap(),
        expected
    );
    assert_eq!(
        scoped.read_receipt(&scope, "op-finished").unwrap(),
        expected
    );
    let OperationReceipt::Replay { status, body } = control
        .begin_operation(
            &grant,
            &installation(),
            Operation::RunSubmit,
            "op-finished",
            &normalized,
        )
        .unwrap()
    else {
        panic!("lookup must leave the retained receipt replayable");
    };
    assert_eq!(status, 202);
    assert_eq!(body, b"response-body-secret");
    assert!(!format!("{expected:?}").contains("response-body-secret"));

    control.set_now(10 + RECEIPT_TTL_MS).unwrap();
    control
        .inner
        .lock()
        .unwrap()
        .scopes
        .get_mut(&scope)
        .unwrap()
        .expired_operations
        .mark("unbound-expiration");
    assert_eq!(
        scoped
            .read_receipt(&scope, "unbound-expiration")
            .unwrap_err(),
        ControlError::Conflict
    );
    for operation_id in ["op-finished", "op-pending"] {
        assert_eq!(
            scoped.read_receipt(&scope, operation_id).unwrap(),
            ReceiptRead {
                state: ReceiptInspection::Expired,
                correlation: None,
            }
        );
    }
    assert_eq!(
        control
            .begin_operation(
                &grant,
                &installation(),
                Operation::RunSubmit,
                "op-finished",
                &normalized,
            )
            .err(),
        Some(ControlError::Expired)
    );
}
