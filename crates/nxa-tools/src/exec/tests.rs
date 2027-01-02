use super::{
    CapturedOutput, SandboxedExecutor, abort_unreadable_pipes, both_pipes_nonblocking,
    cleanup_complete, drain_pipe, wait_result_reaped,
};
use std::io::{self, Cursor, Read};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static TEST_ROOTS: AtomicUsize = AtomicUsize::new(0);

#[cfg(target_os = "macos")]
#[test]
fn plugin_read_grant_is_read_only_and_enables_private_mach_registration() {
    let base = std::env::temp_dir().join(format!(
        "nxa-plugin-grant-profile-{}-{}",
        std::process::id(),
        TEST_ROOTS.fetch_add(1, Ordering::Relaxed)
    ));
    let root = base.join("root");
    let dependency = base.join("runtime");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&dependency).unwrap();
    let dependency = dependency.canonicalize().unwrap();
    assert!(
        SandboxedExecutor::plugin_read_directory(std::path::Path::new("/Applications")).is_err()
    );
    let executor = SandboxedExecutor::with_root(&root)
        .unwrap()
        .with_plugin_read_directory(&dependency)
        .unwrap();
    let scratch = std::path::Path::new("/private/tmp/private-plugin-scratch");
    let command = executor.command(&["/usr/bin/true"], None, Some(scratch));
    let profile = command.get_args().nth(1).unwrap().to_str().unwrap();
    let dependency = super::sbpl_quote(dependency.to_str().unwrap());
    assert!(profile.contains(&format!("(allow file-read* (subpath \"{dependency}\"))")));
    assert!(profile.contains(&format!("(deny file-write* (subpath \"{dependency}\"))")));
    assert!(profile.contains("(allow mach-register)"));
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn plugin_private_socket_rule_is_path_scoped_even_offline() {
    use std::path::Path;
    let mut executor = SandboxedExecutor::with_root(Path::new(env!("CARGO_MANIFEST_DIR")))
        .unwrap()
        .with_network_access(false);
    executor.backend = super::Backend::MacOs("/usr/bin/sandbox-exec".into());
    let scratch = Path::new("/private/tmp/private-plugin-scratch");
    let command = executor.command(&["/usr/bin/true"], None, Some(scratch));
    let profile = command.get_args().nth(1).unwrap().to_str().unwrap();
    assert!(profile.contains(
        "(allow network-bind (local unix-socket (subpath \"/private/tmp/private-plugin-scratch\")))"
    ));
    assert!(profile.contains(
        "(allow file-read* file-write* (subpath \"/private/tmp/private-plugin-scratch\"))"
    ));
    assert!(!profile.contains("(allow mach-register)"));
    assert!(!profile.contains("(allow network-outbound)"));
    let command = executor.command(&["/usr/bin/true"], None, None);
    assert!(
        !command
            .get_args()
            .nth(1)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("network-bind")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_resolver_metadata_is_granted_only_when_network_is_enabled() {
    for enabled in [false, true] {
        let mut executor =
            SandboxedExecutor::with_root(std::path::Path::new(env!("CARGO_MANIFEST_DIR")))
                .unwrap()
                .with_network_access(enabled);
        executor.backend = super::Backend::MacOs("/usr/bin/sandbox-exec".into());
        let command = executor.command(&["/usr/bin/true"], None, None);
        let profile = command.get_args().nth(1).unwrap().to_str().unwrap();
        assert_eq!(
            profile.contains("(allow file-read-metadata (literal \"/var\"))"),
            enabled
        );
        assert!(!profile.contains("(allow file-read* (subpath \"/var\"))"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn network_selection_only_changes_network_namespace_sharing() {
    let root = std::env::temp_dir().join(format!("nxa-network-args-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for enabled in [false, true] {
        let mut executor = SandboxedExecutor::with_root(&root)
            .unwrap()
            .with_network_access(enabled);
        // Command construction can be tested without a provisioned bwrap.
        executor.backend = super::Backend::Linux("/usr/bin/bwrap".into());
        let command = executor.command(&["/usr/bin/true"], None, None);
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        for required in [
            "--unshare-all",
            "--new-session",
            "--die-with-parent",
            "--proc",
            "--dev",
            "--bind",
        ] {
            assert!(args.iter().any(|arg| arg == required));
        }
        assert_eq!(
            args.iter().filter(|arg| *arg == "--share-net").count(),
            usize::from(enabled)
        );
    }
    std::fs::remove_dir(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn plugin_scratch_uses_a_private_mount_without_replacing_the_project() {
    let root = std::env::temp_dir().join(format!("nxa-plugin-mount-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let mut executor = SandboxedExecutor::with_root(&root).unwrap();
    executor.backend = super::Backend::Linux("/usr/bin/bwrap".into());
    let scratch = std::path::Path::new("/run/nxa-plugin-tmp");
    let command = executor.command(&["/usr/bin/true"], None, Some(scratch));
    let args: Vec<_> = command.get_args().collect();
    assert!(
        args.windows(2)
            .any(|a| a[0] == "--tmpfs" && a[1] == scratch.as_os_str())
    );
    assert!(
        args.windows(3)
            .any(|a| a[0] == "--bind" && a[1] == root.as_os_str() && a[2] == root.as_os_str())
    );
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn executor_construction_defers_sandbox_probe() {
    let root = std::env::temp_dir().join(format!(
        "nxa-exec-lazy-probe-{}-{}",
        std::process::id(),
        TEST_ROOTS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).expect("test root is created");
    let executor = SandboxedExecutor::with_root(&root).expect("valid test root");
    assert!(executor.probe.get().is_none());
    drop(executor);
    std::fs::remove_dir_all(&root).expect("test root is removed");
}

#[cfg(target_os = "linux")]
#[test]
fn concurrent_probe_failure_is_cached_and_fails_closed() {
    use super::{Backend, SandboxFailure};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    let root = std::env::temp_dir().join(format!(
        "nxa-exec-probe-failure-{}-{}",
        std::process::id(),
        TEST_ROOTS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let program = root.join("fake-bwrap");
    let marker = root.join("probes");
    std::fs::write(
        &program,
        format!("#!/bin/sh\necho probe >> '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut executor = SandboxedExecutor::with_root(&root).unwrap();
    executor.backend = Backend::Linux(program);
    let executor = Arc::new(executor);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let executor = Arc::clone(&executor);
            scope.spawn(move || {
                assert!(matches!(executor.probe(), Err(SandboxFailure::ProbeFailed)))
            });
        }
    });
    assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 1);
    assert!(!executor.sandbox_available());
    drop(executor);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn probe_timeout_is_cached_and_child_is_stopped() {
    use super::{Backend, SandboxFailure};
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!(
        "nxa-exec-probe-timeout-{}-{}",
        std::process::id(),
        TEST_ROOTS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let program = root.join("fake-bwrap");
    let marker = root.join("finished");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\n/bin/sleep 3\n/usr/bin/touch '{}'\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut executor = SandboxedExecutor::with_root(&root).unwrap();
    executor.backend = Backend::Linux(program);
    assert!(matches!(executor.probe(), Err(SandboxFailure::ProbeFailed)));
    assert!(!executor.sandbox_available());
    std::thread::sleep(std::time::Duration::from_millis(1200));
    assert!(!marker.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn deadline_during_probe_prevents_command_spawn() {
    use super::Backend;
    use nxa_core::{
        ApprovedScope, CallId, CancellationToken, ExecutionStatus, M0_REVISION, NormalizedArgs,
        RunId, ToolCall, ToolContext, ToolId, ToolPort, TurnId,
    };
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!(
        "nxa-exec-probe-deadline-{}-{}",
        std::process::id(),
        TEST_ROOTS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let program = root.join("fake-bwrap");
    let marker = root.join("launches");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho launch >> '{}'\n/bin/sleep 0.3\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut executor = SandboxedExecutor::with_root(&root).unwrap();
    executor.backend = Backend::Linux(program);
    let call = ToolCall::new(
        RunId::new("run").unwrap(),
        TurnId::new("turn").unwrap(),
        CallId::new("call").unwrap(),
        ToolId::new("host_exec", M0_REVISION).unwrap(),
        NormalizedArgs::new(r#"{"argv":["/usr/bin/true"]}"#).unwrap(),
    );
    let context = ToolContext::new(
        4096,
        std::time::Duration::ZERO,
        false,
        ApprovedScope::new("command:test").unwrap(),
    )
    .unwrap()
    .with_control(
        CancellationToken::new(),
        std::time::Instant::now() + std::time::Duration::from_millis(100),
    );
    let result = executor.execute(&call, &context);
    assert_eq!(result.status(), ExecutionStatus::TimedOut);
    assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn cancellation_during_probe_prevents_command_spawn() {
    use super::Backend;
    use nxa_core::{
        ApprovedScope, CallId, CancellationToken, ExecutionStatus, M0_REVISION, NormalizedArgs,
        RunId, ToolCall, ToolContext, ToolId, ToolPort, TurnId,
    };
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!(
        "nxa-exec-probe-cancel-{}-{}",
        std::process::id(),
        TEST_ROOTS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let program = root.join("fake-bwrap");
    let marker = root.join("launches");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho launch >> '{}'\n/bin/sleep 0.3\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut executor = SandboxedExecutor::with_root(&root).unwrap();
    executor.backend = Backend::Linux(program);
    let call = ToolCall::new(
        RunId::new("run").unwrap(),
        TurnId::new("turn").unwrap(),
        CallId::new("call").unwrap(),
        ToolId::new("host_exec", M0_REVISION).unwrap(),
        NormalizedArgs::new(r#"{"argv":["/usr/bin/true"]}"#).unwrap(),
    );
    let token = CancellationToken::new();
    let cancel = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        cancel.cancel();
    });
    let context = ToolContext::new(
        4096,
        std::time::Duration::ZERO,
        false,
        ApprovedScope::new("command:test").unwrap(),
    )
    .unwrap()
    .with_control(
        token,
        std::time::Instant::now() + std::time::Duration::from_secs(2),
    );
    let result = executor.execute(&call, &context);
    canceller.join().unwrap();
    assert_eq!(result.status(), ExecutionStatus::Cancelled);
    assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn output_limit_caps_retention_but_drain_continues_to_eof() {
    let input = Cursor::new(b"abcdefghij".to_vec());
    let mut output = CapturedOutput::new(4);
    let mut input = input;
    drain_pipe(&mut input, &mut output).unwrap();
    assert_eq!(output.bytes, b"abcd");
    assert!(output.truncated);
    assert!(output.eof);
    assert_eq!(input.position(), 10);
}

#[test]
fn task_staging_drain_short_read_preserves_continuation() {
    let limit = super::DRAIN_QUANTUM;
    let first = Cursor::new(b"a");
    let mut body = vec![b'x'; limit];
    body[limit - 1] = b'Z';
    let mut input = first.chain(Cursor::new(body));
    let mut output = CapturedOutput::new(limit);

    drain_pipe(&mut input, &mut output).unwrap();
    assert!(!output.truncated);
    assert!(!output.eof);
    assert_eq!(output.bytes.len(), limit);
    assert_eq!(output.bytes.first(), Some(&b'a'));
    assert_eq!(output.bytes.last(), Some(&b'x'));

    output.bytes.clear();
    drain_pipe(&mut input, &mut output).unwrap();
    assert!(!output.truncated);
    assert!(output.eof);
    assert_eq!(output.bytes, b"Z");
}

struct EndlessReader(usize);

impl Read for EndlessReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0 += 1;
        buffer.fill(b'x');
        Ok(buffer.len())
    }
}

#[test]
fn busy_pipe_drain_yields_after_its_fairness_quantum() {
    let mut reader = EndlessReader(0);
    let mut output = CapturedOutput::new(4);
    drain_pipe(&mut reader, &mut output).unwrap();
    assert_eq!(reader.0, 8);
    assert_eq!(output.bytes, b"xxxx");
    assert!(output.truncated);
    assert!(!output.eof);
}

#[test]
fn cleanup_requires_child_exit_and_eof_on_both_pipes() {
    assert!(!cleanup_complete(true, false, true));
    assert!(!cleanup_complete(true, true, false));
    assert!(!cleanup_complete(false, true, true));
    assert!(cleanup_complete(true, true, true));
}

#[test]
fn one_sided_nonblocking_setup_failure_is_not_accepted() {
    assert!(!both_pipes_nonblocking(
        Ok::<(), io::Error>(()),
        Err(io::Error::other("injected"))
    ));
    assert!(!both_pipes_nonblocking(
        Err(io::Error::other("injected")),
        Ok::<(), io::Error>(())
    ));
    assert!(both_pipes_nonblocking(
        Ok::<(), io::Error>(()),
        Ok::<(), io::Error>(())
    ));
}

#[test]
fn persistent_read_and_wait_errors_do_not_complete_cleanup() {
    struct FailingReader;
    impl Read for FailingReader {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("injected read failure"))
        }
    }

    let mut reader = FailingReader;
    let mut output = CapturedOutput::new(16);
    assert!(drain_pipe(&mut reader, &mut output).is_err());
    assert!(!output.eof);
    assert!(!wait_result_reaped::<(), _>(Err(io::Error::other(
        "injected wait failure"
    ))));
    assert!(!cleanup_complete(false, output.eof, true));
}

#[test]
fn unreadable_pipe_cleanup_closes_reads_without_blocking_drain() {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("yes")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().expect("test child starts");
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    abort_unreadable_pipes(&mut child, stdout, stderr);
    assert!(
        child
            .try_wait()
            .expect("child status is readable")
            .is_some()
    );
}
