use super::*;

#[test]
fn connection_owner_is_not_a_bearer_and_disconnect_withdraws_pending_work() {
    let control = Arc::new(ExtensionControl::new());
    let owner = control.issue_connection(spec(0)).unwrap();
    let mut other = spec(0);
    other.principal = "reviewer".into();
    let sibling = control.issue_connection(other).unwrap();
    assert_ne!(owner.connection(), sibling.connection());
    assert_eq!(
        control.discover(owner.connection(), &installation()),
        Err(ControlError::Unauthorized)
    );
    let transport = owner.transport_token().to_owned();
    assert!(control.discover(&transport, &installation()).is_ok());
    let lease = owner
        .lease_session(Operation::SessionCreate, "same")
        .unwrap();
    let sibling_lease = sibling
        .lease_session(Operation::SessionCreate, "same")
        .unwrap();
    let work = owner
        .authorize_session(Operation::RunSubmit, "same")
        .unwrap();
    let mut reservation = control.reserve_run(&work).unwrap();
    owner.check_session(&work).unwrap();
    assert_eq!(sibling.check_session(&work), Err(ControlError::Forbidden));
    drop(owner);
    assert_eq!(
        control.discover(&transport, &installation()),
        Err(ControlError::Unauthorized)
    );
    assert!(!lease.owns("same", None));
    assert!(sibling_lease.owns("same", None));
    assert_eq!(reservation.admit(), Err(ControlError::Unauthorized));
    assert_eq!(work.recheck(), Err(ControlError::Unauthorized));
    let mut next = spec(0);
    next.generation = 2;
    let replacement = control.issue_connection(next).unwrap();
    assert_eq!(replacement.discover().unwrap().generation, 2);
    assert!(
        replacement
            .authorize_session(Operation::RunSubmit, "same")
            .is_err()
    );
    assert_eq!(
        replacement.check_session(&work),
        Err(ControlError::Forbidden)
    );
}
