use super::*;

#[test]
fn rejects_invalid_settings_before_images_or_docker_preparation() {
    for settings in [
        nxa_config::ToolsSettings {
            network_access: true,
            permission_mode: None,
            list_entry_limit: 0,
            search_file_bytes: 1,
        },
        nxa_config::ToolsSettings {
            network_access: true,
            permission_mode: None,
            list_entry_limit: 1,
            search_file_bytes: 0,
        },
        nxa_config::ToolsSettings {
            network_access: true,
            permission_mode: None,
            list_entry_limit: nxa_core::LIST_ENTRY_LIMIT + 1,
            search_file_bytes: 1,
        },
        nxa_config::ToolsSettings {
            network_access: true,
            permission_mode: None,
            list_entry_limit: 1,
            search_file_bytes: nxa_core::SEARCH_FILE_BYTES + 1,
        },
    ] {
        let error = tool_registrations_with_settings(
            Path::new("/nonexistent"),
            "invalid",
            "invalid",
            &settings,
        )
        .err()
        .unwrap();
        assert_eq!(
            error,
            crate::ContainerError::WorkloadPreparation("tool settings")
        );
    }
}

#[test]
fn workload_config_accepts_local_image_ids_and_repository_digests() {
    let base = config();
    let nonce = test_nonce();
    for image in [
        format!("sha256:{}", "a".repeat(64)),
        format!("example/workload@sha256:{}", "b".repeat(64)),
    ] {
        let config = Config::new(
            &base.workspace,
            &base.resolver_file,
            &image,
            &nonce,
            &base.gateway_id,
        )
        .expect("workload accepts the same immutable references as the gateway");
        assert_eq!(config.image, image);
    }
    for image in ["example/workload:latest", "sha256:abc", "-bad@sha256:abc"] {
        assert!(
            Config::new(
                &base.workspace,
                &base.resolver_file,
                image,
                &nonce,
                &base.gateway_id,
            )
            .is_err()
        );
    }
}

#[test]
fn workload_config_rejects_system_and_docker_control_workspaces() {
    let image = format!("example/workload@sha256:{}", "a".repeat(64));
    let resolver = std::env::temp_dir().join("nxa-resolver-test");
    let id = "f".repeat(64);
    let nonce = test_nonce();

    #[cfg(unix)]
    {
        let system_dir = std::fs::canonicalize("/etc").expect("system config directory");
        assert!(Config::new(&system_dir, &resolver, &image, &nonce, &id).is_err());
    }

    let root = PathBuf::from(std::env::var_os("HOME").expect("test home directory"))
        .join(format!(".nxa-workspace-guard-{}", std::process::id()));
    let home = root.join("home");
    let project = home.join("project");
    let docker = home.join(".docker");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&docker).unwrap();
    let home = std::fs::canonicalize(home).unwrap();
    let project = std::fs::canonicalize(project).unwrap();
    let docker = std::fs::canonicalize(docker).unwrap();

    assert!(is_protected_workspace(&home, Some(&home)));
    assert!(is_protected_workspace(home.parent().unwrap(), Some(&home)));
    assert!(is_protected_workspace(&docker, Some(&home)));
    assert!(!is_protected_workspace(&project, Some(&home)));
    std::fs::remove_dir_all(root).unwrap();
}

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn test_nonce() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    format!(
        "{:016x}{:016x}",
        u64::from(std::process::id()),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(unix)]
struct FakeDocker(PathBuf);

#[cfg(unix)]
impl FakeDocker {
    fn new(script: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "nxa-workload-docker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let executable = dir.join("docker");
        std::fs::write(&executable, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self(executable)
    }

    fn executable(&self) -> &Path {
        &self.0
    }
}

#[cfg(unix)]
impl Drop for FakeDocker {
    fn drop(&mut self) {
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}

#[cfg(unix)]
#[test]
fn docker_runner_uses_default_context_and_preserves_argument_boundaries() {
    let docker = FakeDocker::new(
        "if [ \"$1\" = context ]; then echo unix:///tmp/fake.sock; exit 0; fi\nprintf '%s|%s|' \"$DOCKER_CONTEXT\" \"${DOCKER_HOST-unset}\"\nfor arg in \"$@\"; do printf '<%s>' \"$arg\"; done",
    );
    let runner = DockerRunner::new(docker.executable(), None).unwrap();
    let result = runner
        .run(
            &["argv with spaces".into(), "--literal".into()],
            Duration::from_secs(1),
            128,
        )
        .unwrap();
    assert_eq!(result.status, Some(0));
    assert_eq!(
        result.stdout,
        b"default|unset|<argv with spaces><--literal>"
    );
}

#[cfg(unix)]
#[test]
fn docker_runner_rejects_remote_context_and_bounds_hang_and_output() {
    let remote = FakeDocker::new("if [ \"$1\" = context ]; then echo tcp://remote; exit 0; fi");
    assert!(DockerRunner::new(remote.executable(), None).is_err());

    let docker = FakeDocker::new(
        "if [ \"$1\" = context ]; then echo unix:///tmp/fake.sock; exit 0; fi\nif [ \"$1\" = hang ]; then exec 1>&-; sleep 5; fi\nhead -c 129 /dev/zero",
    );
    let runner = DockerRunner::new(docker.executable(), None).unwrap();
    let started = std::time::Instant::now();
    let timeout = runner
        .run(&["hang".into()], Duration::from_millis(50), 128)
        .unwrap();
    assert!(timeout.timed_out);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(
        runner
            .run(&["flood".into()], Duration::from_secs(1), 128)
            .is_err()
    );
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<FakeState>>);
#[derive(Default)]
struct FakeState {
    calls: Vec<Vec<String>>,
    replies: Vec<ResultBytes>,
}
impl Runner for Fake {
    fn run(&self, args: &[String], _: Duration, _: usize) -> Result<ResultBytes, ()> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(args.to_vec());
        if s.replies.is_empty() {
            return Err(());
        }
        Ok(s.replies.remove(0))
    }
}
fn ok(out: &str) -> ResultBytes {
    ResultBytes {
        status: Some(0),
        stdout: out.as_bytes().to_vec(),
        timed_out: false,
    }
}
fn config() -> Config {
    let path = std::env::current_dir().unwrap();
    let resolver = std::env::temp_dir().join("nxa-resolver-test");
    Config::new(
        &path,
        &resolver,
        &format!("example/workload@sha256:{}", "a".repeat(64)),
        &test_nonce(),
        &"f".repeat(64),
    )
    .unwrap()
}

#[test]
fn workload_limits_require_three_bounded_values() {
    let mut cfg = config();
    cfg.limits = WorkloadLimits::parse("4:8:512").unwrap();
    let argv = Workload::new(Fake::default(), cfg).create_args();
    for flag in [
        "--cpus=4",
        "--memory=8g",
        "--memory-swap=8g",
        "--pids-limit=512",
    ] {
        assert!(argv.iter().any(|arg| arg == flag));
    }
    for invalid in [
        "0:4:256",
        "1:0:32",
        "1:1:4097",
        "2:4",
        "2:4:256:1",
        "65:4:32",
    ] {
        assert!(WorkloadLimits::parse(invalid).is_err());
    }
}

#[test]
fn shell_probe_requires_bash_to_execute_in_the_workload() {
    let fake = Fake::default();
    fake.0.lock().unwrap().replies.extend([
        ok(""),
        ResultBytes {
            status: Some(127),
            ..ok("")
        },
        ResultBytes {
            timed_out: true,
            ..ok("")
        },
    ]);
    let workload = Workload::new(fake.clone(), config());
    let id = "a".repeat(64);
    assert!(workload.probe_shell(&id, ":").is_ok());
    assert!(workload.probe_shell(&id, ":").is_err());
    assert!(workload.probe_shell(&id, ":").is_err());
    assert_eq!(
        fake.0.lock().unwrap().calls[0],
        [
            "exec",
            "--env",
            "BASH_ENV=/dev/null",
            &id,
            "/bin/bash",
            "-c",
            ":"
        ]
    );
}

#[test]
fn plan_mount_is_read_only_and_uses_the_selected_identity() {
    let mut config = config();
    config.read_only = true;
    config.uid = 1234;
    config.gid = 2345;
    let workload = Workload::new(Fake::default(), config);
    let args = workload.create_args();
    assert!(args.windows(2).any(|pair| pair == ["--user", "1234:2345"]));
    assert!(
        args.iter()
            .any(|arg| arg.starts_with("/tmp:") && arg.contains("uid=1234,gid=2345"))
    );
    assert!(
        args.iter()
            .any(|arg| arg.contains("dst=/workspace,") && arg.ends_with(",readonly"))
    );
    assert!(!args.iter().any(|arg| arg.starts_with("/workspace/")));
}

#[test]
#[ignore = "requires local Docker, cached immutable gateway and workload images, and a disposable workspace"]
fn container_mode_switch_recreates_environment_and_revokes_old_scopes() {
    let workspace = std::env::var_os("NXA_TEST_CONTAINER_WORKSPACE").expect("test workspace");
    let gateway = std::env::var("NXA_TEST_GATEWAY_IMAGE").expect("gateway image");
    let image = std::env::var("NXA_TEST_WORKLOAD_IMAGE").expect("workload image");
    let settings = nxa_config::ToolsSettings {
        network_access: false,
        ..Default::default()
    };
    let registrations =
        tool_registrations_with_settings(Path::new(&workspace), &gateway, &image, &settings)
            .unwrap();
    let list = registrations
        .iter()
        .map(ToolRegistration::port)
        .find(|port| port.describe().id().name() == "host_list")
        .unwrap();
    let request = ToolCall::new(
        nxa_core::RunId::new("mode-test").unwrap(),
        nxa_core::TurnId::new("mode-test").unwrap(),
        nxa_core::CallId::new("mode-test").unwrap(),
        list.describe().id().clone(),
        nxa_core::NormalizedArgs::new(r#"{"path":"/workspace"}"#).unwrap(),
    );
    let list_with = |scope| {
        list.execute(
            &request,
            &ToolContext::new(1024, Duration::from_secs(15), false, scope)
                .unwrap()
                .with_control(
                    nxa_core::CancellationToken::new(),
                    std::time::Instant::now() + Duration::from_secs(15),
                ),
        )
        .status()
    };
    let scope = || {
        list.bind_dispatch_scope(ApprovedScope::new("/workspace").unwrap())
            .unwrap()
    };
    let build = scope();
    list.prepare_run_mode(true).unwrap();
    let plan = scope();
    assert_ne!(build, plan);
    assert_eq!(list_with(build.clone()), ExecutionStatus::Denied);
    assert_eq!(list_with(plan.clone()), ExecutionStatus::Succeeded);
    list.prepare_run_mode(true).unwrap();
    assert_eq!(scope(), plan);
    list.prepare_run_mode(false).unwrap();
    assert_ne!(scope(), plan);
    assert_ne!(scope(), build);

    // Cancel only after the remote command has made an observable change.
    // Neither transport may infer rollback or reuse this workload.
    let exec = registrations
        .iter()
        .map(ToolRegistration::port)
        .find(|port| port.describe().id().name() == "host_exec")
        .unwrap();
    let marker = format!("cancel-started-{}", std::process::id());
    let path = Path::new(&workspace).join(&marker);
    assert!(!path.exists());
    let args = serde_json::json!({"shell_command": format!("echo started > {marker}; sleep 30")});
    let call = ToolCall::new(
        request.run().clone(),
        request.turn().clone(),
        nxa_core::CallId::new("cancel-test").unwrap(),
        exec.describe().id().clone(),
        nxa_core::NormalizedArgs::new(args.to_string()).unwrap(),
    );
    let token = nxa_core::CancellationToken::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let context = ToolContext::new(1024, Duration::from_secs(20), false, scope())
        .unwrap()
        .with_control(token.clone(), deadline);
    std::thread::scope(|threads| {
        let result = threads.spawn(|| exec.execute(&call, &context));
        while !path.exists() && !result.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        token.cancel();
        let outcome = result.join().unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "started\n");
        assert_eq!(outcome.effect(), EffectState::Unknown);
        assert_eq!(outcome.evidence(), Evidence::Uncertain);
        assert_eq!(list.backend_state(), BackendState::Unavailable);
    });
}

#[test]
fn create_argv_uses_fixed_security_and_escaped_mount() {
    let f = Fake::default();
    f.0.lock()
        .unwrap()
        .replies
        .push(ok(&format!("{}\n", "b".repeat(64))));
    let mut w = Workload::new(f.clone(), config());
    w.prepare().unwrap();
    let calls = &f.0.lock().unwrap().calls;
    let a = &calls[0];
    assert!(a.contains(&"--cap-drop=ALL".into()));
    assert!(a.contains(&"--read-only".into()));
    assert!(a.contains(&"--init".into()));
    assert!(a.contains(&"--memory-swap=4g".into()));
    assert!(a.contains(&"/usr/local/bin/nxa-keeper".into()));
    assert!(!a.iter().any(|arg| arg.starts_with("--env=PATH=")));
    assert!(!a.iter().any(|arg| arg.starts_with("--env=LC_ALL=")));
    assert!(a.iter().any(|arg| {
        arg == "/workspace/node_modules:rw,exec,nosuid,nodev,size=1g,uid=1000,gid=1000,mode=0755"
    }));
    assert!(a.iter().any(|arg| {
        arg == "/workspace/.next:rw,nosuid,nodev,size=1g,uid=1000,gid=1000,mode=0755"
    }));
    assert_eq!(
        &a[a.len() - 4..],
        &[
            "--entrypoint",
            "/usr/local/bin/nxa-keeper",
            &w.config.image,
            "run"
        ]
    );
    assert!(a.contains(&format!("container:{}", "f".repeat(64))));
    assert!(a.iter().any(|x| x.starts_with("type=bind,src=")
        && x.ends_with(",dst=/workspace,bind-propagation=rprivate,bind-recursive=disabled")));
    assert!(
        a.iter()
            .any(|x| x.contains("dst=/etc/resolv.conf,readonly"))
    );
    assert_eq!(w.state, State::Created);
    w.id = None;
    w.state = State::Removed;
}

#[test]
fn resolver_file_is_private_and_removed_when_owner_drops() {
    let nonce = test_nonce();
    let resolver = ResolverConfigFile::new(&nonce).unwrap();
    assert_eq!(
        std::fs::read(&resolver.path).unwrap(),
        b"nameserver 127.0.0.1\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&resolver.path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let path = resolver.path.clone();
    drop(resolver);
    assert!(!path.exists());
}

#[test]
fn start_failure_cleans_up_in_verified_order() {
    let f = Fake::default();
    let id = "a".repeat(64);
    let config = config();
    let owner = config.owner.clone();
    f.0.lock().unwrap().replies.extend([
        ok(&format!("{id}\n")),
        ResultBytes {
            status: Some(1),
            stdout: vec![],
            timed_out: false,
        },
        ok(&format!("{id}\t{owner}\n")),
        ok(""),
        ok(""),
    ]);
    let mut w = Workload::new(f.clone(), config);
    w.prepare().unwrap();
    assert!(w.start().is_err());
    let calls = &f.0.lock().unwrap().calls;
    assert_eq!(
        calls.iter().map(|c| c[0].as_str()).collect::<Vec<_>>(),
        ["create", "start", "inspect", "stop", "rm"]
    );
    w.state = State::Removed;
}

#[test]
fn inspect_error_never_removes_and_remove_timeout_is_not_retried_on_drop() {
    let f = Fake::default();
    let id = "a".repeat(64);
    f.0.lock().unwrap().replies.extend([
        ok(&format!("{id}\n")),
        ResultBytes {
            status: None,
            stdout: vec![],
            timed_out: true,
        },
    ]);
    let mut w = Workload::new(f.clone(), config());
    w.prepare().unwrap();
    assert!(w.close().is_err());
    assert_eq!(
        f.0.lock()
            .unwrap()
            .calls
            .iter()
            .map(|c| c[0].as_str())
            .collect::<Vec<_>>(),
        ["create", "inspect"]
    );
    w.state = State::Removed;

    let f = Fake::default();
    let config = config();
    let owner = config.owner.clone();
    f.0.lock().unwrap().replies.extend([
        ok(&format!("{id}\n")),
        ok(&format!("{id}\t{owner}\n")),
        ok(""),
        ResultBytes {
            status: None,
            stdout: vec![],
            timed_out: true,
        },
    ]);
    let mut w = Workload::new(f.clone(), config);
    w.prepare().unwrap();
    assert!(w.close().is_err());
    assert_eq!(w.state, State::Unknown);
    let before_drop = f.0.lock().unwrap().calls.len();
    drop(w);
    assert_eq!(f.0.lock().unwrap().calls.len(), before_drop);
}

#[test]
fn malformed_create_output_reconciles_and_workspace_comma_is_rejected() {
    let f = Fake::default();
    let id = "b".repeat(64);
    f.0.lock()
        .unwrap()
        .replies
        .extend([ok("not-an-id\n"), ok(&format!("{id}\n"))]);
    let mut w = Workload::new(f.clone(), config());
    assert!(w.prepare().is_err());
    assert_eq!(w.id.as_deref(), Some(id.as_str()));
    assert_eq!(f.0.lock().unwrap().calls[1][0], "ps");
    w.state = State::Removed;

    let dir = std::env::temp_dir().join(format!("nxa,workload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(
        Config::new(
            &dir,
            &std::env::temp_dir().join("nxa-resolver-test"),
            &format!("example/workload@sha256:{}", "a".repeat(64)),
            &test_nonce(),
            &"f".repeat(64)
        )
        .is_err()
    );
    std::fs::remove_dir(&dir).unwrap();
}
#[test]
fn create_timeout_reconciles_exact_name_and_label() {
    let f = Fake::default();
    let config = config();
    let owner = config.owner.clone();
    let mut s = f.0.lock().unwrap();
    s.replies.extend([
        ResultBytes {
            status: None,
            stdout: vec![],
            timed_out: true,
        },
        ok(&format!("{}\n", "c".repeat(64))),
        ok(&format!("{}\t{owner}\n", "c".repeat(64))),
        ok(""),
        ok(""),
    ]);
    drop(s);
    let mut w = Workload::new(f.clone(), config);
    assert!(w.prepare().is_err());
    assert_eq!(
        w.id.as_deref(),
        Some("cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc")
    );
    assert_eq!(w.state, State::Unknown);
    assert!(
        f.0.lock().unwrap().calls[1]
            .iter()
            .any(|x| x == &format!("label={OWNER_LABEL}={owner}"))
    );
    assert!(
        f.0.lock().unwrap().calls[1]
            .iter()
            .any(|x| x == "--no-trunc")
    );
    drop(w);
    assert_eq!(
        f.0.lock()
            .unwrap()
            .calls
            .iter()
            .map(|call| call[0].as_str())
            .collect::<Vec<_>>(),
        ["create", "ps", "inspect", "stop", "rm"]
    );
}
#[test]
fn readiness_is_not_healthy_and_close_verifies_owner() {
    let f = Fake::default();
    let config = config();
    let owner = config.owner.clone();
    let mut s = f.0.lock().unwrap();
    let id = "d".repeat(64);
    s.replies.extend([
        ok(&format!("{id}\n")),
        ok("started\n"),
        ok(&format!("{id}\t{owner}\ttrue\tstarting\n")),
        ok(&format!("{id}\t{owner}\ttrue\thealthy\n")),
        ok(&format!("{id}\t{owner}\n")),
        ok("stopped\n"),
        ok(""),
    ]);
    drop(s);
    let mut w = Workload::new(f.clone(), config);
    w.prepare().unwrap();
    w.start().unwrap();
    assert_eq!(w.state, State::Ready);
    w.close().unwrap();
    assert_eq!(w.state, State::Removed);
    w.close().unwrap();
    assert_eq!(f.0.lock().unwrap().calls[2][0], "inspect");
}

#[test]
fn unhealthy_keeper_is_cleaned_and_never_becomes_ready() {
    let f = Fake::default();
    let id = "d".repeat(64);
    let config = config();
    let owner = config.owner.clone();
    f.0.lock().unwrap().replies.extend([
        ok(&format!("{id}\n")),
        ok("started\n"),
        ok(&format!("{id}\t{owner}\ttrue\tunhealthy\n")),
        ok(&format!("{id}\t{owner}\n")),
        ok("stopped\n"),
        ok(""),
    ]);
    let mut w = Workload::new(f.clone(), config);
    w.prepare().unwrap();
    assert!(w.start().is_err());
    assert_eq!(w.state, State::Removed);
    assert_eq!(
        f.0.lock()
            .unwrap()
            .calls
            .iter()
            .map(|call| call[0].as_str())
            .collect::<Vec<_>>(),
        ["create", "start", "inspect", "inspect", "stop", "rm"]
    );
}
#[test]
fn foreign_resource_is_never_removed() {
    let f = Fake::default();
    let mut s = f.0.lock().unwrap();
    s.replies.extend([
        ok(&format!("{}\n", "e".repeat(64))),
        ok("different\towner\n"),
    ]);
    drop(s);
    let mut w = Workload::new(f.clone(), config());
    w.prepare().unwrap();
    assert!(w.close().is_err());
    assert_eq!(w.state, State::Unknown);
    assert_eq!(f.0.lock().unwrap().calls.len(), 2);
    w.id = None;
    w.state = State::Removed;
}
