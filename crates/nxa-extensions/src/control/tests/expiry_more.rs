use super::*;

#[test]
fn rollback_refunds_only_the_admitted_slot_and_never_steals_reservations() {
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
    let mut first = control.reserve_run(&scoped).unwrap();
    let pending = control.reserve_run(&scoped).unwrap();
    first.admit().unwrap();
    first.rollback();
    drop(pending);
    let mut next_one = control.reserve_run(&scoped).unwrap();
    let mut next_two = control.reserve_run(&scoped).unwrap();
    assert!(matches!(
        control.reserve_run(&scoped),
        Err(ControlError::Limit)
    ));
    next_one.admit().unwrap();
    next_one.rollback();
    next_two.admit().unwrap();
    assert_eq!(
        control
            .discover(&token, &installation())
            .unwrap()
            .accepted_runs,
        1
    );
}
#[test]
fn revocation_before_admission_refuses_and_after_admission_is_recorded() {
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
    assert!(control.revoke(&token));
    assert!(matches!(
        reservation.admit(),
        Err(ControlError::Unauthorized)
    ));
    assert!(matches!(scoped.recheck(), Err(ControlError::Unauthorized)));

    let token = control
        .issue(GrantSpec {
            generation: 2,
            ..spec(0)
        })
        .unwrap();
    control
        .bind_session(
            &token,
            &installation(),
            Operation::SessionCreate,
            "session-two",
        )
        .unwrap();
    let scoped = control
        .authorize_session(&token, &installation(), Operation::RunSubmit, "session-two")
        .unwrap();
    let mut admitted = control.reserve_run(&scoped).unwrap();
    admitted.admit().unwrap();
    assert_eq!(
        control
            .discover(&token, &installation())
            .unwrap()
            .accepted_runs,
        1
    );
    assert!(control.revoke(&token));
    assert!(matches!(
        control.discover(&token, &installation()),
        Err(ControlError::Unauthorized)
    ));
    admitted.rollback();
    assert!(matches!(
        control.reserve_run(&scoped),
        Err(ControlError::Unauthorized)
    ));
}
#[test]
fn normalized_digest_and_sha256_match_pinned_vectors() {
    assert_eq!(
        hex_encode(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let create = normalized_request(
        Operation::SessionCreate,
        &[],
        &[("provider", "mock"), ("model", "m")],
    )
    .unwrap();
    assert_eq!(
        hex_encode(&create),
        "000000134e58412d4558542d4f5045524154494f4e2f310000000e73657373696f6e2e63726561746500000000000000020000000870726f7669646572000000046d6f636b000000056d6f64656c000000016d"
    );
    assert_eq!(
        hex_encode(
            &operation_digest(
                Operation::SessionCreate,
                &[],
                &[("provider", "mock"), ("model", "m")]
            )
            .unwrap()
        ),
        "fca2f1f6835fe41731a7764b8da70bc9620b08023302971067fe0e45d0242949"
    );
    assert_eq!(
        hex_encode(
            &operation_digest(
                Operation::RunSubmit,
                &["session-one"],
                &[("input", "hello"), ("profile", "extension")]
            )
            .unwrap()
        ),
        "ad5036abee98f8e8dc828756aa327fdd1baf8acdc3eba20e9354e3772ff11ef4"
    );
    assert_eq!(
        hex_encode(
            &operation_digest(
                Operation::RunSubmit,
                &["session-one"],
                &[("input", "中"), ("profile", "extension")]
            )
            .unwrap()
        ),
        "cfb7a37e5a81e83f6ed52653ccc136a42a2232fd34ed9b58402681e91483cdae"
    );
    assert!(
        normalized_request(
            Operation::RunSubmit,
            &["sess%2F"],
            &[("input", "x"), ("profile", "p")]
        )
        .is_err()
    );
    assert_eq!(
        hex_encode(
            &operation_digest(Operation::RunCancel, &["session-one", "run-1"], &[]).unwrap()
        ),
        "1354191eeeb463819e129bf897b93103e79cc8bd9a823c039c0ca095cc3ac5f5"
    );
    assert!(normalized_request(Operation::RunSubmit, &["s"], &[]).is_err());
    assert!(
        normalized_request(
            Operation::RunSubmit,
            &["s"],
            &[("profile", "extension"), ("input", "hello")]
        )
        .is_err()
    );
    assert!(normalized_request(Operation::RunSnapshot, &["s"], &[]).is_err());
    let huge = "x".repeat(MAX_NORMALIZED_BYTES);
    assert!(
        normalized_request(
            Operation::RunSubmit,
            &["s"],
            &[("input", &huge), ("profile", "extension")]
        )
        .is_err()
    );
}
#[test]
fn tombstone_filter_matches_the_pinned_fnv_vector() {
    let mut filter = ExpiredOperations::default();
    filter.mark("op-1");
    assert_eq!(ExpiredOperations::indexes("op-1"), [2844, 2553, 2262]);
    assert_eq!(filter.bits[282], 0x40);
    assert_eq!(filter.bits[319], 0x02);
    assert_eq!(filter.bits[355], 0x10);
    assert_eq!(
        hex_encode(&sha256(&filter.bits)),
        "cb01d6501cf9327169f59edb4e1b2b52e71bb522e4f57dc829f2cbc4775fa43f"
    );
    assert!(filter.contains("op-1"));
    assert!(!filter.contains("op-2"));
    let decoded = ExpiredOperations::from_hex(&filter.to_hex()).unwrap();
    assert_eq!(decoded.bits, filter.bits);
    assert!(ExpiredOperations::from_hex("00").is_err());
}
#[cfg(unix)]
#[test]
fn revision_one_fixture_and_path_lock_ownership_are_strict() {
    use std::os::unix::fs::PermissionsExt;

    let directory = private_dir("fixture");
    let installation = "a".repeat(64);
    let filter = "0".repeat(1024);
    let digest = "0".repeat(64);
    let document = format!(
        r#"{{"version":1,"clock_high_water_ms":100,"floors":[{{"principal":"planner","installation":"{installation}","generation":2}}],"scopes":[{{"principal":"planner","installation":"{installation}","generation":2,"project":"p","models":["m"],"allowed_operations":["run.submit"],"max_sessions":1,"max_runs":2,"expires_ms":1000,"expired_operations":"{filter}","receipts":[{{"id":"op-1","digest":"{digest}","created_ms":50,"resolved_ms":60,"state":"finished","status":201,"correlation":{{"session":"session-one","run":"run-one"}}}}]}}]}}"#
    );
    fs::write(directory.join("receipts.v1.json"), document).unwrap();
    let control = ExtensionControl::open(&directory).unwrap();
    let scope = OperationScope {
        principal: "planner".into(),
        installation: installation.clone(),
        generation: 2,
    };
    let operation = control.inspect_operation(&scope, "op-1").unwrap();
    assert_eq!(operation.state, ReceiptInspection::Finished { status: 201 });
    assert_eq!(operation.correlation.run.as_deref(), Some("run-one"));
    assert!(matches!(
        control.issue(GrantSpec {
            principal: "planner".into(),
            installation: installation.clone(),
            generation: 2,
            expires_ms: 1000,
            ..spec(0)
        }),
        Err(ControlError::Conflict)
    ));

    // A stale writer must not unlink a newer lock now living at the path.
    let lock_path = directory.join("control.lock");
    fs::remove_file(&lock_path).unwrap();
    let second = ExtensionControl::open(&directory).unwrap();
    assert!(lock_path.exists());
    drop(control);
    assert!(lock_path.exists(), "stale handle must not remove new lock");
    assert!(ExtensionControl::open(&directory).is_err());
    drop(second);
    assert!(!lock_path.exists());
    fs::remove_dir_all(&directory).unwrap();

    // Symlinked parent/trailing-slash paths are not canonical and fail.
    let outer = private_dir("symlink-outer");
    let real = private_dir("symlink-real");
    let sub = real.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
    let link = outer.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(ExtensionControl::open(&link).is_err());
    assert!(ExtensionControl::open(link.join("sub")).is_err());
    let trailing = format!("{}/", link.display());
    assert!(ExtensionControl::open(&trailing).is_err());
    fs::remove_dir_all(outer).unwrap();
    fs::remove_dir_all(real).unwrap();
}
#[cfg(unix)]
#[test]
fn durable_open_rejects_non_0700_unknown_fields_oversized_and_symlink_files() {
    use std::os::unix::fs::PermissionsExt;

    let directory = private_dir("open-hardening");
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o300)).unwrap();
    assert!(ExtensionControl::open(&directory).is_err());
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();

    let ledger = directory.join("receipts.v1.json");
    let unknown = r#"{"version":1,"clock_high_water_ms":0,"floors":[],"scopes":[],"extra":true}"#;
    fs::write(&ledger, unknown).unwrap();
    assert!(ExtensionControl::open(&directory).is_err());
    assert_eq!(fs::read_to_string(&ledger).unwrap(), unknown);
    assert!(!directory.join("control.lock").exists());
    fs::remove_file(&ledger).unwrap();

    fs::write(&ledger, vec![b' '; MAX_LEDGER_BYTES + 1]).unwrap();
    assert!(ExtensionControl::open(&directory).is_err());
    assert!(!directory.join("control.lock").exists());
    fs::remove_file(&ledger).unwrap();

    let target = directory.join("target.json");
    fs::write(&target, "{}").unwrap();
    std::os::unix::fs::symlink(&target, &ledger).unwrap();
    assert!(ExtensionControl::open(&directory).is_err());
    assert!(!directory.join("control.lock").exists());
    fs::remove_file(&ledger).unwrap();
    fs::remove_file(&target).unwrap();

    let sub = directory.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(ExtensionControl::open(sub.join("..")).is_err());
    assert!(
        ExtensionControl::open(format!("{}/", directory.display())).is_err(),
        "trailing separator alias must fail open"
    );
    assert!(
        ExtensionControl::open(directory.join(".")).is_err(),
        "interior dot alias must fail open"
    );
    fs::remove_dir_all(&directory).unwrap();
}
