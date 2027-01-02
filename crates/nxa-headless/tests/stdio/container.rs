use super::*;

#[test]
fn container_startup_requires_a_workspace() {
    let output = startup_output(
        "container-no-root",
        &[
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(
        &output,
        "container execution requires an available workspace",
    );
}
#[test]
fn container_startup_refuses_strict_tools() {
    let root = TempDir::new("container-strict");
    let root = root.path.to_str().expect("utf-8 root");
    let output = startup_output(
        "container-strict",
        &[
            "--tools-root",
            root,
            "--strict-tools",
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(
        &output,
        "container execution cannot be combined with --strict-tools",
    );
}
#[cfg(not(feature = "container"))]
#[test]
fn container_startup_requires_the_feature() {
    let root = TempDir::new("container-feature");
    let root = root.path.to_str().expect("utf-8 root");
    let output = startup_output(
        "container-feature",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(&output, "container execution is not enabled in this build");

    let settings = TempDir::new("container-feature-default");
    let base = settings.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .expect("base settings write");
    let output = startup_output(
        "container-feature-default",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root,
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(&output, "container execution is not enabled in this build");
}
#[cfg(all(unix, feature = "container"))]
#[test]
fn container_startup_rejects_a_non_digest_local_image() {
    let root = TempDir::new("container-digest");
    let docker = fake_docker("container-digest-docker", "sha256:not-a-digest");
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root = root.path.to_str().expect("utf-8 root");
    let output = startup_output(
        "container-digest",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    assert_startup_failure(&output, "container image resolution failed");
}
#[cfg(all(unix, feature = "container"))]
#[test]
fn container_preparation_failure_rejects_session_create_as_unavailable() {
    let root = TempDir::new("container-prep-failure");
    let docker = fake_docker(
        "container-prep-failure-docker",
        &format!("sha256:{}", "b".repeat(64)),
    );
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root = root.path.to_str().expect("utf-8 root");
    let mut child = StdioChild::spawn(
        "container-prep-failure",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    child.handshake();
    child.send_value(&request(
        "create-container-failure",
        "session.create",
        json!({}),
    ));
    let reply = child.wait_for_reply("create-container-failure", WAIT);
    assert_eq!(reply["reply"], "rejected", "{reply:?}");
    assert_eq!(reply["error"]["category"], "unavailable", "{reply:?}");
    assert_eq!(reply["error"]["code"], "session-create-failed", "{reply:?}");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
    let stderr = child.stderr();
    assert!(
        stderr.contains("container environment preparation failed"),
        "stderr: {stderr}"
    );
}
#[cfg(all(unix, feature = "container"))]
#[test]
fn ready_reports_container_execution() {
    let root = TempDir::new("container-ready");
    let docker = fake_docker(
        "container-ready-docker",
        &format!("sha256:{}", "a".repeat(64)),
    );
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root = root.path.to_str().expect("utf-8 root");
    let mut child = StdioChild::spawn(
        "container-ready",
        &[
            "--tools-root",
            root,
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["workspace"]["execution"], "container");
    assert_eq!(
        ready["execution"],
        json!({"backend": "container", "permission_mode": null}),
        "container ready reports no local permission mode"
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(all(unix, feature = "container"))]
#[test]
fn launch_default_container_is_not_downgraded_to_local() {
    let root = TempDir::new("container-default-ready");
    let docker = fake_docker(
        "container-default-ready-docker",
        &format!("sha256:{}", "c".repeat(64)),
    );
    let peer = docker.path.join("backend").canonicalize().unwrap();
    let path = docker.path.to_str().expect("utf-8 docker path");
    let root_arg = root.path.to_str().expect("utf-8 root");
    let settings = TempDir::new("container-default-settings");
    let base = settings.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .expect("base settings write");
    let mut child = StdioChild::spawn(
        "container-default-ready",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root_arg,
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[
            ("PATH", path),
            ("NXA_CONTAINER_BACKEND", peer.to_str().unwrap()),
        ],
    );
    child.send_value(&hello(1, 1));
    let ready = child.wait_for_kind("ready", WAIT);
    assert_eq!(ready["workspace"]["execution"], "container");
    assert_eq!(
        ready["execution"],
        json!({"backend": "container", "permission_mode": null})
    );
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
/// Opt-in real container session. Set both image variables to locally cached
/// references and run explicitly:
/// `NXA_TEST_GATEWAY_IMAGE=... NXA_TEST_WORKLOAD_IMAGE=... cargo test -p nxa-headless --features container --test stdio -- --ignored container_session_runs_host_exec`
#[cfg(all(unix, feature = "container"))]
#[test]
#[ignore = "requires Docker and locally cached gateway/workload images"]
fn container_session_runs_host_exec() {
    let (Ok(gateway), Ok(workload)) = (
        std::env::var("NXA_TEST_GATEWAY_IMAGE"),
        std::env::var("NXA_TEST_WORKLOAD_IMAGE"),
    ) else {
        eprintln!("set NXA_TEST_GATEWAY_IMAGE and NXA_TEST_WORKLOAD_IMAGE");
        return;
    };
    let root = TempDir::new("container-session");
    let root_str = root.path.to_str().expect("utf-8 root");
    let mut child = StdioChild::spawn(
        "container-session",
        &[
            "--scripted-provider",
            "--tools-root",
            root_str,
            "--execution",
            "container",
            "--gateway-image",
            &gateway,
            "--workload-image",
            &workload,
        ],
        &[],
    );
    child.handshake();
    let session = create_session(&mut child, "create-container");
    let run = submit(&mut child, "submit-container", &session, "container-exec");
    let mut executed = false;
    loop {
        let frame = child.next_frame(WAIT);
        if frame.get("kind").and_then(Value::as_str) != Some("event")
            || frame.get("run").and_then(Value::as_str) != Some(run.as_str())
        {
            continue;
        }
        match frame["payload"]["type"].as_str() {
            Some("approval-required") => {
                let reply = approve_notice(&mut child, "approve-container", &frame);
                assert_eq!(reply, "accepted");
            }
            Some("tool-finished")
                if frame["payload"]["call"]
                    .as_str()
                    .is_some_and(|call| !call.is_empty()) =>
            {
                executed = true;
            }
            Some("run-finished") => {
                assert_eq!(frame["payload"]["outcome"], "completed");
                break;
            }
            _ => {}
        }
    }
    assert!(executed, "the container host_exec tool finished");
    child.close_stdin();
    assert_eq!(child.wait_exit(WAIT).code(), Some(0));
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn permission_mode_startup_rejects_conflicts_disabled_tools_and_container() {
    let workspace = TempDir::new("permission-mode-workspace");
    let root = workspace.path.to_str().expect("workspace path");
    let output = startup_output(
        "permission-mode-no-root",
        &["--permission-mode", "development"],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode requires enabled local tools");

    let output = startup_output(
        "permission-mode-offline",
        &[
            "--tools-root",
            root,
            "--permission-mode",
            "unrestricted",
            "--network",
            "disabled",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(
        &output,
        "unrestricted permission mode requires enabled tool networking",
    );

    let output = startup_output(
        "permission-mode-conflict",
        &[
            "--tools-root",
            root,
            "--strict-tools",
            "--permission-mode",
            "development",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode conflicts with strict tools");

    let output = startup_output(
        "permission-mode-container",
        &[
            "--tools-root",
            root,
            "--permission-mode",
            "development",
            "--execution",
            "container",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_startup_failure(
        &output,
        "container execution cannot be combined with --permission-mode",
    );

    let settings_dir = TempDir::new("permission-mode-settings");
    let base = settings_dir.path.join("base.json");
    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"tools":{"permission_mode":"development"}}}"#,
    )
    .unwrap();
    let output = startup_output(
        "permission-mode-settings-conflict",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root,
            "--strict-tools",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode conflicts with strict tools");

    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"server_tools":"real"}}}"#,
    )
    .unwrap();
    let output = startup_output(
        "permission-mode-disabled-tools",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--permission-mode",
            "development",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode requires enabled local tools");

    std::fs::write(
        &base,
        br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
    )
    .unwrap();
    let output = startup_output(
        "permission-mode-configured-container",
        &[
            "--base-config",
            base.to_str().expect("base path"),
            "--tools-root",
            root,
            "--permission-mode",
            "development",
            "--gateway-image",
            "gateway:dev",
            "--workload-image",
            "workload:dev",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_startup_failure(&output, "permission mode requires enabled local tools");
}
