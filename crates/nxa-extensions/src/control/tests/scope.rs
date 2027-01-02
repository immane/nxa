use super::*;

#[test]
fn stale_scoped_session_cannot_operate_after_same_id_rebind() {
    let control = Arc::new(ExtensionControl::new());
    let token = control
        .issue(GrantSpec {
            operations: BTreeSet::from([
                Operation::SessionCreate,
                Operation::RunSubmit,
                Operation::ReceiptRead,
            ]),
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
    let OperationReceipt::Reserved(ticket) = control
        .begin_operation_correlated(
            &token,
            &installation(),
            Operation::RunSubmit,
            "op-1",
            b"body",
            OperationCorrelation {
                session: Some("session-one".into()),
                run: None,
            },
        )
        .unwrap()
    else {
        panic!("fresh receipt");
    };
    ticket.finish(Some((201, b"ok".to_vec()))).unwrap();
    let delivery = || control.check_delivery(&token, &installation(), Operation::RunSubmit, "op-1");
    delivery().unwrap();
    let stale_submit = control
        .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
        .unwrap();
    let stale_reader = control
        .authorize_session(
            &token,
            &installation(),
            Operation::ReceiptRead,
            "session-one",
        )
        .unwrap();
    control.release_session(&token, "session-one");
    control
        .bind_session(
            &token,
            &installation(),
            Operation::SessionCreate,
            "session-one",
        )
        .unwrap();

    assert_eq!(stale_submit.recheck(), Err(ControlError::Forbidden));
    assert_eq!(delivery(), Err(ControlError::Forbidden));
    assert_eq!(stale_reader.recheck(), Err(ControlError::Forbidden));
    assert_eq!(
        control.reserve_run(&stale_submit).err(),
        Some(ControlError::Unauthorized)
    );
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert_eq!(
        stale_reader.read_receipt(&scope, "op-1").err(),
        Some(ControlError::Forbidden)
    );

    let fresh_submit = control
        .authorize_session(&token, &installation(), Operation::RunSubmit, "session-one")
        .unwrap();
    fresh_submit.recheck().unwrap();
    drop(control.reserve_run(&fresh_submit).unwrap());
    let fresh_reader = control
        .authorize_session(
            &token,
            &installation(),
            Operation::ReceiptRead,
            "session-one",
        )
        .unwrap();
    assert_eq!(
        fresh_reader.read_receipt(&scope, "op-1").unwrap(),
        ReceiptRead {
            state: ReceiptInspection::Finished { status: 201 },
            correlation: Some(OperationCorrelation {
                session: Some("session-one".into()),
                run: None,
            }),
        }
    );
}
#[test]
fn retiring_scope_drops_revoked_grant_records_and_keeps_floor() {
    let control = Arc::new(ExtensionControl::new());
    control.set_now(0).unwrap();
    let token = control
        .issue(GrantSpec {
            generation: 1,
            expires_ms: 100,
            ..spec(0)
        })
        .unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation(),
        generation: 1,
    };
    assert!(control.revoke(&token));
    control.retire_scope(&scope).unwrap();
    assert!(matches!(
        control.inspect(&token),
        Err(ControlError::Unauthorized)
    ));
    assert!(control.inspect_scope(&scope).unwrap().retired);
    assert!(matches!(
        control.issue(GrantSpec {
            generation: 1,
            expires_ms: 200,
            ..spec(0)
        }),
        Err(ControlError::Conflict)
    ));
}
