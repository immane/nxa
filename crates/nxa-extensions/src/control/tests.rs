mod binding;
mod correlation;
mod expiry;
mod expiry_more;
mod replay;
mod scope;

use super::*;

fn spec(now: u64) -> GrantSpec {
    GrantSpec {
        principal: "planner".into(),
        installation: "a".repeat(64),
        generation: 1,
        project: "project-a".into(),
        models: vec!["model-a".into()],
        operations: BTreeSet::from([
            Operation::SessionCreate,
            Operation::RunSubmit,
            Operation::RunCancel,
            Operation::RunSnapshot,
        ]),
        max_sessions: 1,
        max_runs: 2,
        expires_ms: now + 100,
    }
}

fn installation() -> String {
    "a".repeat(64)
}

#[cfg(unix)]
fn private_dir(label: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "nxa-control-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    fs::canonicalize(path).unwrap()
}

#[cfg(unix)]
fn durable_test_control(directory: &Path) -> (Arc<ExtensionControl>, String) {
    let control = Arc::new(ExtensionControl::open(directory).unwrap());
    control.set_now(100).unwrap();
    let token = control
        .issue(GrantSpec {
            expires_ms: 1_000_000,
            ..spec(100)
        })
        .unwrap();
    (control, token)
}
